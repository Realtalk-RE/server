package payments

import (
	"context"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"testing"
	"time"

	"github.com/google/uuid"
	stripe "github.com/stripe/stripe-go/v84"
)

func TestConfigFromLookupRequiresAllSettings(t *testing.T) {
	complete := map[string]string{
		"STRIPE_SECRET_KEY":     "sk_test_abc",
		"STRIPE_WEBHOOK_SECRET": "whsec_abc",
		"BASE_URL":              "https://realtalk.test/",
	}

	tests := []struct {
		name    string
		missing string
	}{
		{name: "complete"},
		{name: "missing secret key", missing: "STRIPE_SECRET_KEY"},
		{name: "missing webhook secret", missing: "STRIPE_WEBHOOK_SECRET"},
		{name: "missing base url", missing: "BASE_URL"},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			values := map[string]string{}
			for k, v := range complete {
				values[k] = v
			}
			delete(values, test.missing)

			cfg, err := configFromLookup(func(key string) string { return values[key] })
			if test.missing != "" {
				if err == nil {
					t.Fatal("expected an error")
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if cfg.BaseURL != "https://realtalk.test" {
				t.Fatalf("base URL was not trimmed: %q", cfg.BaseURL)
			}
		})
	}
}

type fakeStripe struct {
	status int
	body   string
	path   string
	form   url.Values
	header http.Header
}

func (fake *fakeStripe) creator(t *testing.T) *StripeCheckoutSessionCreator {
	t.Helper()
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		raw, _ := io.ReadAll(r.Body)
		fake.path, fake.header = r.URL.Path, r.Header.Clone()
		fake.form, _ = url.ParseQuery(string(raw))
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(fake.status)
		_, _ = w.Write([]byte(fake.body))
	}))
	t.Cleanup(server.Close)
	backends := stripe.NewBackendsWithConfig(&stripe.BackendConfig{URL: stripe.String(server.URL), MaxNetworkRetries: stripe.Int64(0)})
	return &StripeCheckoutSessionCreator{client: stripe.NewClient("sk_test_local", stripe.WithBackends(backends)), baseURL: "https://api.test"}
}

func TestStripeCheckoutSendsStoredCustomerExpiryAndIdempotencyKey(t *testing.T) {
	fake := &fakeStripe{status: http.StatusOK, body: `{"id":"cs_1","url":"https://stripe.test/cs_1","status":"open"}`}

	session, err := fake.creator(t).CreateCheckoutSession(context.Background(), CheckoutRequest{
		AccountID: uuid.New(), PriceID: "price_m", Mode: CheckoutModeSubscription, CustomerID: "cus_kept",
		IdempotencyKey: "checkout-abc", ExpiresAt: time.Unix(1800000000, 0),
	})

	if err != nil {
		t.Fatal(err)
	}
	if session.ID != "cs_1" || session.URL != "https://stripe.test/cs_1" || session.Status != CheckoutSessionOpen {
		t.Fatalf("session = %+v", session)
	}
	if fake.form.Get("customer") != "cus_kept" || fake.form.Get("expires_at") != "1800000000" || fake.header.Get("Idempotency-Key") != "checkout-abc" {
		t.Fatalf("form %v key %q", fake.form, fake.header.Get("Idempotency-Key"))
	}
}

func TestStripeCheckoutForAFirstTimeBuyerOmitsCustomerAndExpiry(t *testing.T) {
	fake := &fakeStripe{status: http.StatusOK, body: `{"id":"cs_1","url":"u","status":"open"}`}

	if _, err := fake.creator(t).CreateCheckoutSession(context.Background(), CheckoutRequest{AccountID: uuid.New(), PriceID: "p", Mode: CheckoutModePayment, IdempotencyKey: "k"}); err != nil {
		t.Fatal(err)
	}
	if fake.form.Has("customer") || fake.form.Has("expires_at") {
		t.Fatalf("form = %v", fake.form)
	}
}

func TestStripeIdempotencyKeyInUseMeansCheckoutInProgress(t *testing.T) {
	fake := &fakeStripe{status: http.StatusConflict, body: `{"error":{"type":"invalid_request_error","code":"idempotency_key_in_use","message":"in use"}}`}

	_, err := fake.creator(t).CreateCheckoutSession(context.Background(), CheckoutRequest{AccountID: uuid.New(), PriceID: "p", Mode: CheckoutModeSubscription, IdempotencyKey: "k"})

	if !errors.Is(err, ErrCheckoutInProgress) {
		t.Fatalf("got %v", err)
	}
}

func TestStripeFetchReadsCompletedSessionSubscription(t *testing.T) {
	fake := &fakeStripe{status: http.StatusOK, body: `{"id":"cs_1","status":"complete","subscription":"sub_9"}`}

	session, err := fake.creator(t).FetchCheckoutSession(context.Background(), "cs_1")

	if err != nil || session.Status != CheckoutSessionComplete || session.SubscriptionID != "sub_9" {
		t.Fatalf("session %+v err %v", session, err)
	}
}

type stripeReply struct {
	status int
	body   string
}

type sentCheckout struct {
	form url.Values
	key  string
}

func scriptedCreator(t *testing.T, replies ...stripeReply) (*StripeCheckoutSessionCreator, *[]sentCheckout) {
	t.Helper()
	sent := &[]sentCheckout{}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		raw, _ := io.ReadAll(r.Body)
		form, _ := url.ParseQuery(string(raw))
		reply := replies[min(len(*sent), len(replies)-1)]
		*sent = append(*sent, sentCheckout{form: form, key: r.Header.Get("Idempotency-Key")})
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(reply.status)
		_, _ = w.Write([]byte(reply.body))
	}))
	t.Cleanup(server.Close)
	backends := stripe.NewBackendsWithConfig(&stripe.BackendConfig{URL: stripe.String(server.URL), MaxNetworkRetries: stripe.Int64(0)})
	return &StripeCheckoutSessionCreator{client: stripe.NewClient("sk_test_local", stripe.WithBackends(backends)), baseURL: "https://api.test"}, sent
}

func missingResource(param string) stripeReply {
	return stripeReply{status: http.StatusBadRequest, body: `{"error":{"type":"invalid_request_error","code":"resource_missing","param":"` + param + `","message":"gone"}}`}
}

var openedSession = stripeReply{status: http.StatusOK, body: `{"id":"cs_2","url":"https://stripe.test/cs_2","status":"open"}`}

func requestForCustomer(customer string) CheckoutRequest {
	return CheckoutRequest{AccountID: uuid.New(), PriceID: "price_m", Mode: CheckoutModeSubscription, CustomerID: customer, IdempotencyKey: "checkout-abc"}
}

func TestStripeCheckoutForADeletedCustomerStartsOverAsANewCustomer(t *testing.T) {
	creator, sent := scriptedCreator(t, missingResource("customer"), openedSession)

	session, err := creator.CreateCheckoutSession(context.Background(), requestForCustomer("cus_gone"))

	if err != nil || session.ID != "cs_2" {
		t.Fatalf("session %+v err %v", session, err)
	}
	if len(*sent) != 2 {
		t.Fatalf("requests = %d, want 2", len(*sent))
	}
	retry := (*sent)[1]
	if retry.form.Has("customer") || retry.key == (*sent)[0].key || retry.key == "" {
		t.Fatalf("retry form %v key %q", retry.form, retry.key)
	}
}

func TestStripeCheckoutRetriesADeletedCustomerOnlyOnce(t *testing.T) {
	creator, sent := scriptedCreator(t, missingResource("customer"))

	_, err := creator.CreateCheckoutSession(context.Background(), requestForCustomer("cus_gone"))

	if err == nil || len(*sent) != 2 {
		t.Fatalf("err %v after %d requests", err, len(*sent))
	}
}

func TestStripeCheckoutDoesNotRetryWhenThePriceIsMissing(t *testing.T) {
	creator, sent := scriptedCreator(t, missingResource("line_items[0][price]"))

	_, err := creator.CreateCheckoutSession(context.Background(), requestForCustomer("cus_kept"))

	if err == nil || len(*sent) != 1 {
		t.Fatalf("err %v after %d requests", err, len(*sent))
	}
}

func TestStripeFetchTreatsAnUnknownSessionAsExpired(t *testing.T) {
	fake := &fakeStripe{status: http.StatusNotFound, body: `{"error":{"type":"invalid_request_error","code":"resource_missing","message":"no such session"}}`}

	session, err := fake.creator(t).FetchCheckoutSession(context.Background(), "cs_gone")

	if err != nil || session.Status != CheckoutSessionExpired {
		t.Fatalf("session %+v err %v", session, err)
	}
}

func TestStripeExpireTargetsTheSession(t *testing.T) {
	fake := &fakeStripe{status: http.StatusOK, body: `{"id":"cs_1","status":"expired"}`}

	if err := fake.creator(t).ExpireCheckoutSession(context.Background(), "cs_1"); err != nil {
		t.Fatal(err)
	}
	if fake.path != "/v1/checkout/sessions/cs_1/expire" {
		t.Fatalf("path = %q", fake.path)
	}
}
