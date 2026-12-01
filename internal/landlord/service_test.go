package landlord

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

// memoryStore keeps just enough state to exercise the service rules.
type memoryStore struct {
	managers map[uuid.UUID]*Manager
	reviews  map[uuid.UUID]map[uuid.UUID]NewReview
	reports  []PriceReport
	lines    []PriceLine
	deals    map[string]SharedDeal
}

func newMemoryStore() *memoryStore {
	return &memoryStore{managers: map[uuid.UUID]*Manager{}, reviews: map[uuid.UUID]map[uuid.UUID]NewReview{}, deals: map[string]SharedDeal{}}
}

func (s *memoryStore) rollUp(viewer uuid.UUID, m Manager) Manager {
	m.Reviews, m.Months, m.LateMonths, m.Ratings, m.Mine = 0, 0, 0, Ratings{}, nil
	for author, r := range s.reviews[m.ID] {
		m.Reviews++
		m.Months += r.Months
		m.LateMonths += r.LateMonths
		m.Ratings.PaysOnTime += float64(r.PaysOnTime)
		m.Ratings.NoSurpriseFees += float64(r.NoSurpriseFees)
		m.Ratings.AnswersFast += float64(r.AnswersFast)
		m.Ratings.GoodTenants += float64(r.GoodTenants)
		if author == viewer {
			m.Mine = &Review{Body: r.Body}
		}
	}
	if m.Reviews > 0 {
		n := float64(m.Reviews)
		m.Ratings = Ratings{m.Ratings.PaysOnTime / n, m.Ratings.NoSurpriseFees / n, m.Ratings.AnswersFast / n, m.Ratings.GoodTenants / n}
	}
	return m
}

func (s *memoryStore) ListManagers(ctx context.Context, viewer uuid.UUID, market string) ([]Manager, error) {
	var out []Manager
	for _, m := range s.managers {
		if m.Market == market {
			out = append(out, s.rollUp(viewer, *m))
		}
	}
	return out, nil
}

func (s *memoryStore) GetManager(ctx context.Context, viewer, id uuid.UUID) (Manager, error) {
	m, ok := s.managers[id]
	if !ok {
		return Manager{}, ErrNotFound
	}
	return s.rollUp(viewer, *m), nil
}

func (s *memoryStore) CreateManager(ctx context.Context, actor, id uuid.UUID, input NewManager, at time.Time) error {
	for _, m := range s.managers {
		if m.Market == input.Market && strings.EqualFold(m.Name, input.Name) {
			return ErrDuplicate
		}
	}
	s.managers[id] = &Manager{ID: id, Market: input.Market, Name: input.Name, Area: input.Area, Fees: input.Fees}
	return nil
}

func (s *memoryStore) SaveReview(ctx context.Context, actor, managerID uuid.UUID, input NewReview, at time.Time) error {
	if _, ok := s.managers[managerID]; !ok {
		return ErrNotFound
	}
	if s.reviews[managerID] == nil {
		s.reviews[managerID] = map[uuid.UUID]NewReview{}
	}
	s.reviews[managerID][actor] = input
	return nil
}

func (s *memoryStore) DeleteReview(ctx context.Context, actor, managerID uuid.UUID) error {
	delete(s.reviews[managerID], actor)
	return nil
}

func (s *memoryStore) PriceZips(ctx context.Context) ([]ZipSummary, error) { return nil, nil }

func (s *memoryStore) PriceSummary(ctx context.Context, zip string) ([]PriceLine, error) {
	return s.lines, nil
}

func (s *memoryStore) CreatePriceReport(ctx context.Context, report PriceReport) error {
	s.reports = append(s.reports, report)
	return nil
}

func (s *memoryStore) DeletePriceReport(ctx context.Context, actor, id uuid.UUID) error {
	for i, report := range s.reports {
		if report.ID == id && report.Author == actor {
			s.reports = append(s.reports[:i], s.reports[i+1:]...)
			return nil
		}
	}
	return ErrNotFound
}

func (s *memoryStore) CreateSharedDeal(ctx context.Context, deal SharedDeal) error {
	s.deals[deal.Token] = deal
	return nil
}

func (s *memoryStore) GetSharedDeal(ctx context.Context, token string) (SharedDeal, error) {
	deal, ok := s.deals[token]
	if !ok {
		return SharedDeal{}, ErrNotFound
	}
	return deal, nil
}

func (s *memoryStore) DeleteSharedDeal(ctx context.Context, actor uuid.UUID, token string) error {
	deal, ok := s.deals[token]
	if !ok || deal.AuthorID != actor {
		return ErrNotFound
	}
	delete(s.deals, token)
	return nil
}

func newTestService() (*Service, *memoryStore, *time.Time) {
	store := newMemoryStore()
	service := NewService(store)
	now := time.Date(2026, 11, 15, 12, 0, 0, 0, time.UTC)
	service.now = func() time.Time { return now }
	return service, store, &now
}

func goodReview() NewReview {
	return NewReview{PaysOnTime: 2, NoSurpriseFees: 2, AnswersFast: 3, GoodTenants: 3, Doors: 2, Months: 14, LateMonths: 5, Body: " Late every third month. "}
}

func TestManagerReviewFlow(t *testing.T) {
	service, _, _ := newTestService()
	ctx := context.Background()
	alice, bob := uuid.New(), uuid.New()

	manager, err := service.AddManager(ctx, alice, NewManager{Market: "phx", Name: "  Desert   Key PM ", Area: "Mesa, Tempe"})
	if err != nil {
		t.Fatal(err)
	}
	if manager.Name != "Desert Key PM" || manager.Market != "PHX" {
		t.Fatalf("manager = %+v", manager)
	}
	if _, err := service.AddManager(ctx, bob, NewManager{Market: "PHX", Name: "desert key pm"}); !errors.Is(err, ErrDuplicate) {
		t.Fatalf("duplicate: err = %v", err)
	}

	if _, err := service.Review(ctx, alice, manager.ID, goodReview()); err != nil {
		t.Fatal(err)
	}
	other := goodReview()
	other.PaysOnTime, other.Months, other.LateMonths = 4, 10, 0
	manager, err = service.Review(ctx, bob, manager.ID, other)
	if err != nil {
		t.Fatal(err)
	}
	if manager.Reviews != 2 || manager.Ratings.PaysOnTime != 3 || manager.Months != 24 || manager.LateMonths != 5 || manager.Mine == nil {
		t.Fatalf("rolled up = %+v", manager)
	}

	manager, _ = service.DeleteReview(ctx, bob, manager.ID)
	if manager.Reviews != 1 || manager.Mine != nil {
		t.Fatalf("after delete = %+v", manager)
	}
}

func TestReviewValidation(t *testing.T) {
	cases := map[string]func(*NewReview){
		"rating 0":         func(r *NewReview) { r.PaysOnTime = 0 },
		"rating 6":         func(r *NewReview) { r.GoodTenants = 6 },
		"no doors":         func(r *NewReview) { r.Doors = 0 },
		"late over months": func(r *NewReview) { r.LateMonths = r.Months + 1 },
		"long body":        func(r *NewReview) { r.Body = strings.Repeat("a", 601) },
	}
	for name, mutate := range cases {
		t.Run(name, func(t *testing.T) {
			service, _, _ := newTestService()
			review := goodReview()
			mutate(&review)
			if _, err := service.Review(context.Background(), uuid.New(), uuid.New(), review); !errors.Is(err, ErrInvalid) {
				t.Fatalf("err = %v, want ErrInvalid", err)
			}
		})
	}
}

func TestReportPriceValidation(t *testing.T) {
	service, store, _ := newTestService()
	ctx := context.Background()
	actor := uuid.New()
	if _, err := service.ReportPrice(ctx, actor, "85204", "plumber-visit", 189, "2026-11-02"); err != nil {
		t.Fatal(err)
	}
	if len(store.reports) != 1 || store.reports[0].Amount != 189 {
		t.Fatalf("reports = %+v", store.reports)
	}
	bad := [][4]string{
		{"8520", "plumber-visit", "1", "2026-11-02"},
		{"85204", "astrologer", "1", "2026-11-02"},
		{"85204", "rekey", "1", "2026-12-01"}, // future
		{"85204", "rekey", "1", "2023-01-01"}, // too old
		{"85204", "rekey", "1", "11/02/2026"},
	}
	for _, c := range bad {
		if _, err := service.ReportPrice(ctx, actor, c[0], c[1], 1, c[3]); !errors.Is(err, ErrInvalid) {
			t.Errorf("%v: err = %v, want ErrInvalid", c, err)
		}
	}
	if _, err := service.ReportPrice(ctx, actor, "85204", "rekey", -1, "2026-11-02"); !errors.Is(err, ErrInvalid) {
		t.Errorf("negative amount: err = %v", err)
	}
}

func TestPricesFollowServiceOrder(t *testing.T) {
	service, store, _ := newTestService()
	store.lines = []PriceLine{{Service: "rekey"}, {Service: "tenant-screening"}, {Service: "plumber-visit"}}
	lines, err := service.Prices(context.Background(), "85204")
	if err != nil {
		t.Fatal(err)
	}
	got := []string{lines[0].Service, lines[1].Service, lines[2].Service}
	if strings.Join(got, ",") != "tenant-screening,plumber-visit,rekey" {
		t.Fatalf("order = %v", got)
	}
	if _, err := service.Prices(context.Background(), "abc"); !errors.Is(err, ErrInvalid) {
		t.Fatalf("bad zip: err = %v", err)
	}
}

func TestSharedDealLifecycle(t *testing.T) {
	service, _, now := newTestService()
	ctx := context.Background()
	sender := uuid.New()

	deal, err := service.ShareDeal(ctx, sender, NewSharedDeal{
		SenderName: "Dana", Phone: "(602) 555-0142", Statement: "This house would cost us about $196 a month.",
		Breakdown: []Line{{"Rent coming in", "$2,450"}, {"Loan, tax, insurance", "$2,277"}},
		Image:     "/design/homes/mesa-ranch.svg",
	})
	if err != nil {
		t.Fatal(err)
	}
	if len(deal.Token) < 22 || deal.Phone != "6025550142" || !deal.ExpiresAt.Equal(now.Add(SharedDealTTL)) {
		t.Fatalf("deal = %+v", deal)
	}
	if got, err := service.SharedDeal(ctx, deal.Token); err != nil || got.SenderName != "Dana" {
		t.Fatalf("get: %+v %v", got, err)
	}
	if _, err := service.SharedDeal(ctx, "short"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("malformed token: err = %v", err)
	}
	if err := service.UnshareDeal(ctx, uuid.New(), deal.Token); !errors.Is(err, ErrNotFound) {
		t.Fatalf("someone else's deal: err = %v", err)
	}

	*now = now.Add(SharedDealTTL)
	if _, err := service.SharedDeal(ctx, deal.Token); !errors.Is(err, ErrNotFound) {
		t.Fatalf("expired: err = %v", err)
	}
}

func TestShareDealValidation(t *testing.T) {
	cases := map[string]NewSharedDeal{
		"no name":       {Statement: "x"},
		"no statement":  {SenderName: "Dana"},
		"bad phone":     {SenderName: "Dana", Statement: "x", Phone: "call me"},
		"bad image":     {SenderName: "Dana", Statement: "x", Image: "javascript:alert(1)"},
		"too many rows": {SenderName: "Dana", Statement: "x", Breakdown: make([]Line, 7)},
		"empty row":     {SenderName: "Dana", Statement: "x", Breakdown: []Line{{"", ""}}},
	}
	for name, input := range cases {
		t.Run(name, func(t *testing.T) {
			service, _, _ := newTestService()
			if _, err := service.ShareDeal(context.Background(), uuid.New(), input); !errors.Is(err, ErrInvalid) {
				t.Fatalf("err = %v, want ErrInvalid", err)
			}
		})
	}
}

func TestRoutes(t *testing.T) {
	service, _, _ := newTestService()
	handler := NewHTTPHandler(service)
	mux := http.NewServeMux()
	handler.PublicRoutes(mux)
	handler.Routes(mux)
	actor := uuid.New()

	signedIn := func(method, path, body string) *httptest.ResponseRecorder {
		request := httptest.NewRequest(method, path, strings.NewReader(body))
		request = request.WithContext(accounts.WithUserID(context.Background(), actor))
		response := httptest.NewRecorder()
		mux.ServeHTTP(response, request)
		return response
	}

	response := signedIn(http.MethodPost, "/api/v1/shared-deals", `{"sender_name":"Dana","statement":"About $196 a month.","breakdown":[{"label":"Rent","value":"$2,450"}]}`)
	if response.Code != http.StatusCreated {
		t.Fatalf("share status = %d: %s", response.Code, response.Body)
	}
	var created struct {
		Token string `json:"token"`
		Path  string `json:"path"`
	}
	_ = json.NewDecoder(response.Body).Decode(&created)
	if created.Path != "/share/"+created.Token {
		t.Fatalf("created = %+v", created)
	}

	// Anyone with the link, signed out, never cached by a shared cache.
	response = httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/shared-deals/"+created.Token, nil))
	if response.Code != http.StatusOK || response.Header().Get("Cache-Control") != "private, no-store" {
		t.Fatalf("get status = %d cache = %q", response.Code, response.Header().Get("Cache-Control"))
	}

	response = httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/managers?market=NYC", nil))
	if response.Code != http.StatusBadRequest {
		t.Fatalf("bad market status = %d", response.Code)
	}

	response = httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodPost, "/api/v1/prices", strings.NewReader(`{}`)))
	if response.Code != http.StatusUnauthorized {
		t.Fatalf("signed-out report status = %d", response.Code)
	}
}

func TestDeletePriceReportOwnerOnly(t *testing.T) {
	service, store, _ := newTestService()
	ctx := context.Background()
	owner := uuid.New()
	id, err := service.ReportPrice(ctx, owner, "85204", "plumber-visit", 189, "2026-11-02")
	if err != nil {
		t.Fatal(err)
	}
	if len(store.reports) != 1 || store.reports[0].ID != id {
		t.Fatalf("returned id %s, reports = %+v", id, store.reports)
	}

	refused := map[string]struct {
		actor uuid.UUID
		id    string
	}{
		"another member's report": {uuid.New(), id.String()},
		"unknown report":          {owner, uuid.NewString()},
		"malformed id":            {owner, "not-a-uuid"},
		"empty id":                {owner, ""},
	}
	for name, test := range refused {
		t.Run(name, func(t *testing.T) {
			if err := service.DeletePriceReport(ctx, test.actor, test.id); !errors.Is(err, ErrNotFound) {
				t.Fatalf("err = %v, want ErrNotFound", err)
			}
			if len(store.reports) != 1 {
				t.Fatalf("reports = %+v, want the report kept", store.reports)
			}
		})
	}

	if err := service.DeletePriceReport(ctx, owner, id.String()); err != nil {
		t.Fatal(err)
	}
	if len(store.reports) != 0 {
		t.Fatalf("reports = %+v", store.reports)
	}
	if err := service.DeletePriceReport(ctx, owner, id.String()); !errors.Is(err, ErrNotFound) {
		t.Fatalf("second delete: err = %v, want ErrNotFound", err)
	}
}

func TestDeletePriceReportRoute(t *testing.T) {
	service, store, _ := newTestService()
	handler := NewHTTPHandler(service)
	mux := http.NewServeMux()
	handler.PublicRoutes(mux)
	handler.Routes(mux)
	owner := uuid.New()

	send := func(actor uuid.UUID, method, path, body string) *httptest.ResponseRecorder {
		request := httptest.NewRequest(method, path, strings.NewReader(body))
		if actor != uuid.Nil {
			request = request.WithContext(accounts.WithUserID(context.Background(), actor))
		}
		response := httptest.NewRecorder()
		mux.ServeHTTP(response, request)
		return response
	}

	created := send(owner, http.MethodPost, "/api/v1/prices", `{"zip":"85204","service":"rekey","amount":90,"paid_on":"2026-11-02"}`)
	if created.Code != http.StatusNoContent {
		t.Fatalf("create status = %d: %s", created.Code, created.Body)
	}
	location := created.Header().Get("Location")
	if location != "/api/v1/prices/reports/"+store.reports[0].ID.String() {
		t.Fatalf("Location = %q", location)
	}

	if got := send(uuid.Nil, http.MethodDelete, location, ""); got.Code != http.StatusUnauthorized {
		t.Fatalf("signed-out delete status = %d", got.Code)
	}
	other := send(uuid.New(), http.MethodDelete, location, "")
	if other.Code != http.StatusNotFound || other.Header().Get("Content-Type") != "application/json" {
		t.Fatalf("other member delete status = %d: %s", other.Code, other.Body)
	}
	if len(store.reports) != 1 {
		t.Fatalf("reports = %+v, want the report kept", store.reports)
	}
	if got := send(owner, http.MethodDelete, location, ""); got.Code != http.StatusNoContent {
		t.Fatalf("owner delete status = %d: %s", got.Code, got.Body)
	}
	if len(store.reports) != 0 {
		t.Fatalf("reports = %+v", store.reports)
	}
}
