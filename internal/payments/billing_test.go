package payments

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

type subscriptionReaderStub struct {
	subscription *Subscription
	gotAccount   uuid.UUID
}

func (stub *subscriptionReaderStub) CurrentSubscription(_ context.Context, _ string, accountID uuid.UUID) (*Subscription, error) {
	stub.gotAccount = accountID
	return stub.subscription, nil
}

type portalStub struct{ customer, returnURL string }

func (stub *portalStub) CreatePortalSession(_ context.Context, customerID, returnURL string) (string, error) {
	stub.customer, stub.returnURL = customerID, returnURL
	return "https://billing.stripe.test/session", nil
}

type priceStub struct{}

func (priceStub) FetchPrice(_ context.Context, priceID string) (Price, error) {
	return Price{ID: priceID, UnitAmount: 1200, Currency: "usd", Interval: "month"}, nil
}

func billingHandler(reader SubscriptionReader, portal PortalSessionCreator) *HTTPHandler {
	handler := NewHTTPHandler(nil, "whsec", []string{"https://realtalk.test"})
	handler.EnableBilling(reader, portal, priceStub{})
	return handler
}

func signedIn(r *http.Request, id uuid.UUID) *http.Request {
	return r.WithContext(accounts.WithUserID(r.Context(), id))
}

func TestBillingRequiresSignIn(t *testing.T) {
	handler := billingHandler(&subscriptionReaderStub{}, &portalStub{})
	for _, route := range []struct {
		method string
		serve  http.HandlerFunc
	}{{http.MethodGet, handler.Billing}, {http.MethodPost, handler.CreatePortalSession}} {
		rec := httptest.NewRecorder()
		route.serve(rec, httptest.NewRequest(route.method, "/", nil))
		if rec.Code != http.StatusUnauthorized {
			t.Fatalf("%s: got %d, want 401", route.method, rec.Code)
		}
	}
}

func TestBillingWithNoPlan(t *testing.T) {
	handler := billingHandler(&subscriptionReaderStub{}, &portalStub{})
	rec := httptest.NewRecorder()
	handler.Billing(rec, signedIn(httptest.NewRequest(http.MethodGet, "/api/v1/me/billing", nil), uuid.New()))
	if rec.Code != http.StatusOK {
		t.Fatalf("got %d, want 200", rec.Code)
	}
	var body map[string]any
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if plan, ok := body["plan"]; !ok || plan != nil {
		t.Fatalf("plan = %v, want null", body["plan"])
	}
}

func TestBillingReportsOwnPlanWithPrice(t *testing.T) {
	account := uuid.New()
	reader := &subscriptionReaderStub{subscription: &Subscription{AccountID: account, StripeCustomerID: "cus_1", PriceID: "price_m", Status: "active"}}
	handler := billingHandler(reader, &portalStub{})
	rec := httptest.NewRecorder()
	handler.Billing(rec, signedIn(httptest.NewRequest(http.MethodGet, "/api/v1/me/billing", nil), account))

	if reader.gotAccount != account {
		t.Fatalf("read account %v, want the signed-in %v", reader.gotAccount, account)
	}
	var body billingView
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if body.Plan == nil || body.Plan.Status != "active" || body.Plan.UnitAmount == nil || *body.Plan.UnitAmount != 1200 || body.Plan.Interval != "month" {
		t.Fatalf("plan = %+v", body.Plan)
	}
	if strings.Contains(rec.Body.String(), "cus_1") {
		t.Fatal("billing response must not expose the Stripe customer ID")
	}
}

func TestPortalWithNoPlanConflicts(t *testing.T) {
	handler := billingHandler(&subscriptionReaderStub{}, &portalStub{})
	rec := httptest.NewRecorder()
	handler.CreatePortalSession(rec, signedIn(httptest.NewRequest(http.MethodPost, "/", nil), uuid.New()))
	if rec.Code != http.StatusConflict {
		t.Fatalf("got %d, want 409", rec.Code)
	}
}

func TestPortalOpensOwnCustomerAndReturnsToSettings(t *testing.T) {
	account := uuid.New()
	portal := &portalStub{}
	handler := billingHandler(&subscriptionReaderStub{subscription: &Subscription{StripeCustomerID: "cus_mine"}}, portal)

	req := httptest.NewRequest(http.MethodPost, "/api/v1/billing-portal-sessions", nil)
	req.Header.Set("Origin", "https://evil.test")
	rec := httptest.NewRecorder()
	handler.CreatePortalSession(rec, signedIn(req, account))

	if rec.Code != http.StatusOK {
		t.Fatalf("got %d, want 200", rec.Code)
	}
	if portal.customer != "cus_mine" {
		t.Fatalf("portal customer = %q", portal.customer)
	}
	if portal.returnURL != "https://realtalk.test/me/settings/billing" {
		t.Fatalf("return URL = %q, want the trusted origin", portal.returnURL)
	}
}

func planFields(t *testing.T, subscription Subscription) map[string]any {
	t.Helper()
	handler := billingHandler(&subscriptionReaderStub{subscription: &subscription}, &portalStub{})
	rec := httptest.NewRecorder()
	handler.Billing(rec, signedIn(httptest.NewRequest(http.MethodGet, "/api/v1/me/billing", nil), uuid.New()))
	var body struct {
		Plan map[string]any `json:"plan"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	return body.Plan
}

func TestBillingReportsAScheduledCancellation(t *testing.T) {
	cancelAt := time.Date(2027, 1, 15, 8, 0, 0, 0, time.UTC)
	plan := planFields(t, Subscription{Status: "active", CancelAtPeriodEnd: true, CancelAt: &cancelAt})

	if plan["cancel_at_period_end"] != true || plan["cancel_at"] != "2027-01-15T08:00:00Z" {
		t.Fatalf("plan = %v", plan)
	}
}

func TestBillingReportsARenewingPlanWithExplicitFalseAndNull(t *testing.T) {
	plan := planFields(t, Subscription{Status: "active"})

	periodEnd, hasPeriodEnd := plan["cancel_at_period_end"]
	cancelAt, hasCancelAt := plan["cancel_at"]
	if !hasPeriodEnd || periodEnd != false || !hasCancelAt || cancelAt != nil {
		t.Fatalf("plan = %v", plan)
	}
}
