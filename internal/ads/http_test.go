package ads

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

type stubUseCases struct {
	served      *Ad
	clickTarget string
	clickErr    error
	reviewed    []Decision
	topUps      []int64
	created     []NewAd
}

func (cases *stubUseCases) CreateAd(_ context.Context, accountID uuid.UUID, input NewAd) (Ad, error) {
	cases.created = append(cases.created, input)
	return Ad{ID: uuid.New(), AccountID: accountID, Headline: input.Headline, Status: StatusPending}, nil
}

func (cases *stubUseCases) Dashboard(context.Context, uuid.UUID) (Dashboard, error) {
	return Dashboard{BalanceCents: 5000}, nil
}

func (cases *stubUseCases) ChangeStatus(context.Context, uuid.UUID, uuid.UUID, AdStatus) error {
	return nil
}

func (cases *stubUseCases) StartTopUp(_ context.Context, _ uuid.UUID, amountCents int64, _ string) (string, error) {
	cases.topUps = append(cases.topUps, amountCents)
	return "https://checkout.stripe.test/session", nil
}

func (cases *stubUseCases) Pending(context.Context, uuid.UUID) ([]Ad, error) { return nil, nil }

func (cases *stubUseCases) Review(_ context.Context, _, _ uuid.UUID, decision Decision) error {
	cases.reviewed = append(cases.reviewed, decision)
	return nil
}

func (cases *stubUseCases) Serve(context.Context, Topic) (*Ad, error) { return cases.served, nil }

func (cases *stubUseCases) Click(context.Context, uuid.UUID) (string, error) {
	return cases.clickTarget, cases.clickErr
}

type stubReviewers struct{ allowed bool }

func (reviewers stubReviewers) Allowed(context.Context) bool { return reviewers.allowed }

func newTestMux(cases *stubUseCases, allowed bool) *http.ServeMux {
	handler := NewHTTPHandler(cases, stubReviewers{allowed: allowed}, func(*http.Request) string { return "https://realtalk.test" })
	mux := http.NewServeMux()
	handler.PublicRoutes(mux)
	handler.Routes(mux)
	return mux
}

func signedIn(request *http.Request) *http.Request {
	return request.WithContext(accounts.WithUserID(request.Context(), uuid.New()))
}

func TestServeNeverExposesTheDestinationLink(t *testing.T) {
	adID := uuid.New()
	cases := &stubUseCases{served: &Ad{ID: adID, Headline: "Hello", URL: "https://www.secret.example.com/path?x=1"}}
	recorder := httptest.NewRecorder()

	newTestMux(cases, false).ServeHTTP(recorder, httptest.NewRequest(http.MethodGet, "/api/v1/ads?topic=news", nil))

	if recorder.Code != http.StatusOK {
		t.Fatalf("status = %d", recorder.Code)
	}
	if strings.Contains(recorder.Body.String(), "/path") || strings.Contains(recorder.Body.String(), "x=1") {
		t.Fatalf("response leaks more than the host: %s", recorder.Body.String())
	}
	var body struct {
		Ad servedAdView `json:"ad"`
	}
	if err := json.Unmarshal(recorder.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if body.Ad.Host != "secret.example.com" {
		t.Fatalf("host = %q", body.Ad.Host)
	}
	if body.Ad.ClickPath != "/api/v1/ads/"+adID.String()+"/click" {
		t.Fatalf("click path = %q", body.Ad.ClickPath)
	}
	if recorder.Header().Get("Cache-Control") != "no-store" {
		t.Fatalf("cache control = %q", recorder.Header().Get("Cache-Control"))
	}
}

func TestServeWithNoAdReturnsNull(t *testing.T) {
	recorder := httptest.NewRecorder()
	newTestMux(&stubUseCases{}, false).ServeHTTP(recorder, httptest.NewRequest(http.MethodGet, "/api/v1/ads?topic=forums", nil))

	if recorder.Code != http.StatusOK || strings.TrimSpace(recorder.Body.String()) != `{"ad":null}` {
		t.Fatalf("status = %d, body = %s", recorder.Code, recorder.Body.String())
	}
}

func TestServeRejectsUnknownTopic(t *testing.T) {
	recorder := httptest.NewRecorder()
	newTestMux(&stubUseCases{}, false).ServeHTTP(recorder, httptest.NewRequest(http.MethodGet, "/api/v1/ads?topic=podcasts", nil))

	if recorder.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, want 400", recorder.Code)
	}
}

func TestClickRedirectsToTheStoredLink(t *testing.T) {
	cases := &stubUseCases{clickTarget: "https://example.com/austin"}
	recorder := httptest.NewRecorder()
	newTestMux(cases, false).ServeHTTP(recorder, httptest.NewRequest(http.MethodGet, "/api/v1/ads/"+uuid.NewString()+"/click", nil))

	if recorder.Code != http.StatusFound || recorder.Header().Get("Location") != "https://example.com/austin" {
		t.Fatalf("status = %d, location = %q", recorder.Code, recorder.Header().Get("Location"))
	}
}

func TestClickOnUnknownAdIsNotFound(t *testing.T) {
	cases := &stubUseCases{clickErr: ErrNotFound}
	recorder := httptest.NewRecorder()
	newTestMux(cases, false).ServeHTTP(recorder, httptest.NewRequest(http.MethodGet, "/api/v1/ads/"+uuid.NewString()+"/click", nil))

	if recorder.Code != http.StatusNotFound {
		t.Fatalf("status = %d, want 404", recorder.Code)
	}
}

func TestAdvertiserRoutesNeedSignIn(t *testing.T) {
	routes := []struct{ method, path, body string }{
		{http.MethodGet, "/api/v1/me/ads", ""},
		{http.MethodPost, "/api/v1/me/ads", `{}`},
		{http.MethodPut, "/api/v1/me/ads/" + uuid.NewString() + "/status", `{"status":"paused"}`},
		{http.MethodPost, "/api/v1/me/ads/top-ups", `{"amount_cents":2500}`},
		{http.MethodGet, "/api/v1/review/ads", ""},
		{http.MethodPatch, "/api/v1/review/ads/" + uuid.NewString(), `{"decision":"approve"}`},
	}
	for _, route := range routes {
		recorder := httptest.NewRecorder()
		newTestMux(&stubUseCases{}, true).ServeHTTP(recorder, httptest.NewRequest(route.method, route.path, strings.NewReader(route.body)))
		if recorder.Code != http.StatusUnauthorized {
			t.Fatalf("%s %s: status = %d, want 401", route.method, route.path, recorder.Code)
		}
	}
}

func TestReviewNeedsAReviewer(t *testing.T) {
	cases := &stubUseCases{}
	request := signedIn(httptest.NewRequest(http.MethodPatch, "/api/v1/review/ads/"+uuid.NewString(), strings.NewReader(`{"decision":"approve"}`)))
	recorder := httptest.NewRecorder()

	newTestMux(cases, false).ServeHTTP(recorder, request)

	if recorder.Code != http.StatusForbidden || len(cases.reviewed) != 0 {
		t.Fatalf("status = %d, reviewed = %v", recorder.Code, cases.reviewed)
	}
}

func TestReviewerCanApprove(t *testing.T) {
	cases := &stubUseCases{}
	request := signedIn(httptest.NewRequest(http.MethodPatch, "/api/v1/review/ads/"+uuid.NewString(), strings.NewReader(`{"decision":"approve"}`)))
	recorder := httptest.NewRecorder()

	newTestMux(cases, true).ServeHTTP(recorder, request)

	if recorder.Code != http.StatusNoContent || len(cases.reviewed) != 1 || cases.reviewed[0] != DecisionApprove {
		t.Fatalf("status = %d, reviewed = %v", recorder.Code, cases.reviewed)
	}
}

func TestReviewQueueNeedsAReviewer(t *testing.T) {
	recorder := httptest.NewRecorder()
	newTestMux(&stubUseCases{}, false).ServeHTTP(recorder, signedIn(httptest.NewRequest(http.MethodGet, "/api/v1/review/ads", nil)))

	if recorder.Code != http.StatusForbidden {
		t.Fatalf("status = %d, want 403", recorder.Code)
	}
}

func TestCreateRejectsUnknownFields(t *testing.T) {
	cases := &stubUseCases{}
	body := `{"headline":"h","body":"b","cta":"c","url":"https://example.com","topic":"news","status":"active"}`
	recorder := httptest.NewRecorder()

	newTestMux(cases, false).ServeHTTP(recorder, signedIn(httptest.NewRequest(http.MethodPost, "/api/v1/me/ads", strings.NewReader(body))))

	if recorder.Code != http.StatusBadRequest || len(cases.created) != 0 {
		t.Fatalf("status = %d, created = %v", recorder.Code, cases.created)
	}
}

func TestTopUpReturnsCheckoutLink(t *testing.T) {
	cases := &stubUseCases{}
	recorder := httptest.NewRecorder()

	newTestMux(cases, false).ServeHTTP(recorder, signedIn(httptest.NewRequest(http.MethodPost, "/api/v1/me/ads/top-ups", strings.NewReader(`{"amount_cents":5000}`))))

	if recorder.Code != http.StatusOK || len(cases.topUps) != 1 || cases.topUps[0] != 5000 {
		t.Fatalf("status = %d, top-ups = %v", recorder.Code, cases.topUps)
	}
	if !strings.Contains(recorder.Body.String(), "checkout.stripe.test") {
		t.Fatalf("body = %s", recorder.Body.String())
	}
}
