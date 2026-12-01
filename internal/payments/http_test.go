package payments

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
	stripe "github.com/stripe/stripe-go/v84"
	stripewebhook "github.com/stripe/stripe-go/v84/webhook"
)

type checkoutServiceStub struct{ err error }

func (stub checkoutServiceStub) CreateCheckoutSession(context.Context, uuid.UUID, string, CheckoutMode, string, string) (string, error) {
	return "", stub.err
}

func TestCheckoutConflictsReturn409WithAHumanMessage(t *testing.T) {
	tests := []struct {
		name string
		err  error
		body string
	}{
		{name: "already subscribed", err: ErrAlreadySubscribed, body: `{"error":"You already have Plus. Manage it in Settings."}`},
		{name: "wrapped already subscribed", err: fmt.Errorf("resume: %w", ErrAlreadySubscribed), body: `{"error":"You already have Plus. Manage it in Settings."}`},
		{name: "subscription needs attention", err: ErrSubscriptionNeedsAttention, body: `{"error":"Your Plus subscription needs attention. Update billing in Settings."}`},
		{name: "checkout already starting", err: fmt.Errorf("stripe: %w", ErrCheckoutInProgress), body: `{"error":"A checkout is already starting. Try again in a moment."}`},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			handler := NewHTTPHandler(nil, "whsec", []string{"https://realtalk.test"})
			handler.checkout = checkoutServiceStub{err: test.err}
			request := httptest.NewRequest(http.MethodPost, "/api/v1/checkout-sessions", strings.NewReader(`{"price_id":"price_m","mode":"subscription"}`))
			rec := httptest.NewRecorder()

			handler.CreateCheckoutSession(rec, signedIn(request, uuid.New()))

			if rec.Code != http.StatusConflict || strings.TrimSpace(rec.Body.String()) != test.body {
				t.Fatalf("got %d %s", rec.Code, rec.Body.String())
			}
			if rec.Header().Get("Content-Type") != "application/json" {
				t.Fatalf("content type = %q", rec.Header().Get("Content-Type"))
			}
		})
	}
}

func TestUnexpectedCheckoutFailureStaysA500WithoutDetail(t *testing.T) {
	handler := NewHTTPHandler(nil, "whsec", []string{"https://realtalk.test"})
	handler.checkout = checkoutServiceStub{err: errors.New("secret detail")}
	request := httptest.NewRequest(http.MethodPost, "/", strings.NewReader(`{"price_id":"price_m","mode":"subscription"}`))
	rec := httptest.NewRecorder()

	handler.CreateCheckoutSession(rec, signedIn(request, uuid.New()))

	if rec.Code != http.StatusInternalServerError || strings.Contains(rec.Body.String(), "secret detail") {
		t.Fatalf("got %d %s", rec.Code, rec.Body.String())
	}
}

type webhookStub struct{ event WebhookEvent }

func (stub *webhookStub) HandleWebhookEvent(_ context.Context, event WebhookEvent) error {
	stub.event = event
	return nil
}

func TestWebhookPassesTheEventCreationTimeToTheService(t *testing.T) {
	stub := &webhookStub{}
	handler := NewHTTPHandler(nil, "whsec_test", nil)
	handler.webhooks = stub
	signed := stripewebhook.GenerateTestSignedPayload(&stripewebhook.UnsignedPayload{
		Secret: "whsec_test",
		Payload: []byte(fmt.Sprintf(`{"id":"evt_1","object":"event","api_version":%q,"created":1750000000,
			"type":"customer.subscription.updated","data":{"object":{"id":"sub_1"}}}`, stripe.APIVersion)),
	})
	request := httptest.NewRequest(http.MethodPost, "/api/v1/stripe/webhook", strings.NewReader(string(signed.Payload)))
	request.Header.Set("Stripe-Signature", signed.Header)
	rec := httptest.NewRecorder()

	handler.Webhook(rec, request)

	if rec.Code != http.StatusOK || !stub.event.CreatedAt.Equal(time.Unix(1750000000, 0)) {
		t.Fatalf("code %d event %+v", rec.Code, stub.event)
	}
}
