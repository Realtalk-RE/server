package portfolio

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

type memoryStore struct {
	rows map[uuid.UUID]map[uuid.UUID]Property
}

func newMemoryStore() *memoryStore {
	return &memoryStore{rows: map[uuid.UUID]map[uuid.UUID]Property{}}
}

func (store *memoryStore) List(_ context.Context, owner uuid.UUID) ([]Property, error) {
	var list []Property
	for _, property := range store.rows[owner] {
		list = append(list, property)
	}
	return list, nil
}

func (store *memoryStore) Create(_ context.Context, owner uuid.UUID, property Property) error {
	if store.rows[owner] == nil {
		store.rows[owner] = map[uuid.UUID]Property{}
	}
	store.rows[owner][property.ID] = property
	return nil
}

func (store *memoryStore) Update(_ context.Context, owner uuid.UUID, property Property) (bool, error) {
	if _, ok := store.rows[owner][property.ID]; !ok {
		return false, nil
	}
	store.rows[owner][property.ID] = property
	return true, nil
}

func (store *memoryStore) Delete(_ context.Context, owner, id uuid.UUID) (bool, error) {
	if _, ok := store.rows[owner][id]; !ok {
		return false, nil
	}
	delete(store.rows[owner], id)
	return true, nil
}

func duplex() Input {
	return Input{
		Name: " Tempe duplex ", City: "Tempe", Market: "phx", Type: "duplex", Units: 2,
		PurchasePrice: 410000, CurrentValue: 455000, LoanBalance: 300000,
		MonthlyRent: 3600, MonthlyMortgage: 2100, MonthlyExpenses: 860,
	}
}

func TestNormalizedTrimsAndUppercasesMarket(t *testing.T) {
	clean, err := duplex().Normalized()
	if err != nil {
		t.Fatal(err)
	}
	if clean.Name != "Tempe duplex" || clean.Market != "PHX" {
		t.Fatalf("clean = %+v", clean)
	}
}

func TestNormalizedDefaultsUnitsToOne(t *testing.T) {
	input := duplex()
	input.Units = 0
	clean, err := input.Normalized()
	if err != nil || clean.Units != 1 {
		t.Fatalf("units = %d, err = %v", clean.Units, err)
	}
}

func TestNormalizedRejectsBadFields(t *testing.T) {
	cases := map[string]func(*Input){
		"empty name":       func(in *Input) { in.Name = "  " },
		"empty city":       func(in *Input) { in.City = "" },
		"unknown market":   func(in *Input) { in.Market = "NYC" },
		"unknown type":     func(in *Input) { in.Type = "castle" },
		"negative rent":    func(in *Input) { in.MonthlyRent = -1 },
		"too many units":   func(in *Input) { in.Units = maxUnits + 1 },
		"huge loan":        func(in *Input) { in.LoanBalance = maxDollars + 1 },
		"name too long":    func(in *Input) { in.Name = strings.Repeat("a", maxNameRunes+1) },
		"address too long": func(in *Input) { in.Address = strings.Repeat("a", maxAddressRunes+1) },
	}
	for name, mutate := range cases {
		input := duplex()
		mutate(&input)
		if _, err := input.Normalized(); !errors.Is(err, ErrInvalid) {
			t.Errorf("%s: err = %v, want ErrInvalid", name, err)
		}
	}
}

func TestSummarizeAddsDoorsCashFlowAndEquity(t *testing.T) {
	clean, _ := duplex().Normalized()
	land := Input{Name: "Lot", City: "Buckeye", Type: "land", Units: 1, PurchasePrice: 90000}
	summary := Summarize([]Property{{Input: clean}, {Input: land}})
	want := Summary{Properties: 2, Doors: 3, Markets: 1, MonthlyRent: 3600, MonthlyCashFlow: 640, Value: 545000, Equity: 245000}
	if summary != want {
		t.Fatalf("summary = %+v, want %+v", summary, want)
	}
}

func TestServiceKeepsEachOwnersPropertiesApart(t *testing.T) {
	service := NewService(newMemoryStore())
	alice, bob := uuid.New(), uuid.New()
	added, err := service.Add(context.Background(), alice, duplex())
	if err != nil {
		t.Fatal(err)
	}
	if err := service.Remove(context.Background(), bob, added.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("bob removing alice's home: err = %v", err)
	}
	if _, err := service.Edit(context.Background(), bob, added.ID, duplex()); !errors.Is(err, ErrNotFound) {
		t.Fatalf("bob editing alice's home: err = %v", err)
	}
	list, _, _ := service.List(context.Background(), bob)
	if len(list) != 0 {
		t.Fatalf("bob sees %d homes", len(list))
	}
}

func TestServiceEditReplacesTheNumbers(t *testing.T) {
	service := NewService(newMemoryStore())
	service.now = func() time.Time { return time.Date(2026, 11, 16, 0, 0, 0, 0, time.UTC) }
	owner := uuid.New()
	added, _ := service.Add(context.Background(), owner, duplex())
	changed := duplex()
	changed.MonthlyRent = 3800
	edited, err := service.Edit(context.Background(), owner, added.ID, changed)
	if err != nil {
		t.Fatal(err)
	}
	if edited.MonthlyCashFlow() != 840 {
		t.Fatalf("cash flow = %d", edited.MonthlyCashFlow())
	}
}

func serve(t *testing.T, service *Service, owner uuid.UUID, method, path, body string) *httptest.ResponseRecorder {
	t.Helper()
	mux := http.NewServeMux()
	NewHTTPHandler(service).Routes(mux)
	request := httptest.NewRequest(method, path, strings.NewReader(body))
	if body != "" {
		request.Header.Set("Content-Type", "application/json")
	}
	if owner != uuid.Nil {
		request = request.WithContext(accounts.WithUserID(context.Background(), owner))
	}
	recorder := httptest.NewRecorder()
	mux.ServeHTTP(recorder, request)
	return recorder
}

func TestHTTPRequiresSignIn(t *testing.T) {
	recorder := serve(t, NewService(newMemoryStore()), uuid.Nil, http.MethodGet, "/api/v1/portfolio", "")
	if recorder.Code != http.StatusUnauthorized {
		t.Fatalf("status = %d", recorder.Code)
	}
}

func TestHTTPAddThenListReturnsTotals(t *testing.T) {
	service := NewService(newMemoryStore())
	owner := uuid.New()
	created := serve(t, service, owner, http.MethodPost, "/api/v1/portfolio",
		`{"name":"Mesa ranch","city":"Mesa","market":"PHX","type":"single-family","monthly_rent":2100,"monthly_mortgage":1500,"monthly_expenses":300,"purchase_price":380000,"loan_balance":290000}`)
	if created.Code != http.StatusCreated {
		t.Fatalf("create status = %d, body = %s", created.Code, created.Body)
	}
	listed := serve(t, service, owner, http.MethodGet, "/api/v1/portfolio", "")
	var body struct {
		Properties []propertyView `json:"properties"`
		Summary    summaryView    `json:"summary"`
	}
	if err := json.Unmarshal(listed.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if len(body.Properties) != 1 || body.Properties[0].MonthlyCashFlow != 300 || body.Properties[0].Equity != 90000 {
		t.Fatalf("properties = %+v", body.Properties)
	}
	if body.Summary.Doors != 1 || body.Summary.MonthlyCashFlow != 300 {
		t.Fatalf("summary = %+v", body.Summary)
	}
}

func TestHTTPRejectsUnknownFieldsAndBadValues(t *testing.T) {
	service := NewService(newMemoryStore())
	owner := uuid.New()
	unknown := serve(t, service, owner, http.MethodPost, "/api/v1/portfolio", `{"name":"x","city":"y","type":"land","owner_id":"z"}`)
	invalidType := serve(t, service, owner, http.MethodPost, "/api/v1/portfolio", `{"name":"x","city":"y","type":"castle"}`)
	if unknown.Code != http.StatusBadRequest || invalidType.Code != http.StatusBadRequest {
		t.Fatalf("unknown = %d, invalid type = %d", unknown.Code, invalidType.Code)
	}
}

func TestHTTPDeleteMissingIsNotFound(t *testing.T) {
	recorder := serve(t, NewService(newMemoryStore()), uuid.New(), http.MethodDelete, "/api/v1/portfolio/"+uuid.NewString(), "")
	if recorder.Code != http.StatusNotFound {
		t.Fatalf("status = %d", recorder.Code)
	}
}

func postWith(t *testing.T, contentType, body string) *httptest.ResponseRecorder {
	t.Helper()
	mux := http.NewServeMux()
	NewHTTPHandler(NewService(newMemoryStore())).Routes(mux)
	request := httptest.NewRequest(http.MethodPost, "/api/v1/portfolio", strings.NewReader(body))
	if contentType != "" {
		request.Header.Set("Content-Type", contentType)
	}
	request = request.WithContext(accounts.WithUserID(context.Background(), uuid.New()))
	recorder := httptest.NewRecorder()
	mux.ServeHTTP(recorder, request)
	return recorder
}

func errorMessage(t *testing.T, recorder *httptest.ResponseRecorder) string {
	t.Helper()
	var body struct {
		Error string `json:"error"`
	}
	if err := json.Unmarshal(recorder.Body.Bytes(), &body); err != nil {
		t.Fatalf("error body is not JSON: %s", recorder.Body)
	}
	return body.Error
}

func TestHTTPMalformedJSONSaysTheBodyIsNotValidJSON(t *testing.T) {
	recorder := postWith(t, "application/json", `{"name":"x",`)
	if recorder.Code != http.StatusBadRequest || errorMessage(t, recorder) != "request body is not valid JSON" {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body)
	}
}

func TestHTTPEmptyBodySaysTheBodyIsEmpty(t *testing.T) {
	recorder := postWith(t, "application/json", "")
	if recorder.Code != http.StatusBadRequest || errorMessage(t, recorder) != "request body is empty" {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body)
	}
}

func TestHTTPWrongFieldTypeNamesTheField(t *testing.T) {
	recorder := postWith(t, "application/json", `{"name":"x","city":"y","type":"land","units":"many"}`)
	if recorder.Code != http.StatusBadRequest || errorMessage(t, recorder) != "units must be a whole number" {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body)
	}
}

func TestHTTPUnknownFieldNamesTheField(t *testing.T) {
	recorder := postWith(t, "application/json", `{"name":"x","city":"y","type":"land","owner_id":"z"}`)
	if recorder.Code != http.StatusBadRequest || errorMessage(t, recorder) != "unknown field owner_id" {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body)
	}
}

func TestHTTPTrailingJSONIsRejected(t *testing.T) {
	recorder := postWith(t, "application/json", `{"name":"x","city":"y","type":"land"}{"name":"z"}`)
	if recorder.Code != http.StatusBadRequest || errorMessage(t, recorder) != "request body must contain one JSON object" {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body)
	}
}

func TestHTTPNonObjectJSONIsRejected(t *testing.T) {
	recorder := postWith(t, "application/json", `["name"]`)
	if recorder.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body)
	}
}

func TestHTTPOversizedBodyIsTooLarge(t *testing.T) {
	body := `{"name":"` + strings.Repeat("a", maxRequestBytes) + `"}`
	recorder := postWith(t, "application/json", body)
	if recorder.Code != http.StatusRequestEntityTooLarge || errorMessage(t, recorder) != "request body is too large" {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body)
	}
}

func TestHTTPNonJSONContentTypeIsUnsupported(t *testing.T) {
	recorder := postWith(t, "text/plain", `{"name":"x","city":"y","type":"land"}`)
	if recorder.Code != http.StatusUnsupportedMediaType {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body)
	}
}

func TestHTTPJSONContentTypeWithCharsetIsAccepted(t *testing.T) {
	recorder := postWith(t, "application/json; charset=utf-8", `{"name":"x","city":"y","type":"land"}`)
	if recorder.Code != http.StatusCreated {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body)
	}
}

func TestHTTPFractionalAndHugeNumbersAreRejected(t *testing.T) {
	for _, body := range []string{
		`{"name":"x","city":"y","type":"land","monthly_rent":1.5}`,
		`{"name":"x","city":"y","type":"land","purchase_price":99999999999999999999}`,
		`{"name":"x","city":"y","type":"land","units":-1}`,
	} {
		recorder := postWith(t, "application/json", body)
		if recorder.Code != http.StatusBadRequest {
			t.Fatalf("%s: status = %d, body = %s", body, recorder.Code, recorder.Body)
		}
	}
}
