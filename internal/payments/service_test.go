package payments

import (
	"context"
	"errors"
	"fmt"
	"testing"

	"github.com/google/uuid"
)

type checkoutStub struct {
	url            string
	err            error
	idempotencyKey string
}

func (stub *checkoutStub) CreateCheckoutSession(_ context.Context, _ uuid.UUID, _ string, _ CheckoutMode, idempotencyKey string, _ string) (string, error) {
	stub.idempotencyKey = idempotencyKey
	return stub.url, stub.err
}

type subscriptionStoreStub struct {
	upserted Subscription
	err      error
}

func (stub *subscriptionStoreStub) UpsertSubscription(_ context.Context, _ string, subscription Subscription) error {
	stub.upserted = subscription
	return stub.err
}

type purchaseStoreStub struct {
	upserted Purchase
	err      error
}

func (stub *purchaseStoreStub) UpsertPurchase(_ context.Context, _ string, purchase Purchase) error {
	stub.upserted = purchase
	return stub.err
}

type priceFetcherStub struct {
	prices map[string]Price
	err    error
}

func (stub priceFetcherStub) FetchPrice(_ context.Context, priceID string) (Price, error) {
	if stub.err != nil {
		return Price{}, stub.err
	}
	return stub.prices[priceID], nil
}

type emailStub struct {
	to      string
	subject string
	err     error
}

func (stub *emailStub) SendEmail(_ context.Context, to, subject, _ string) error {
	stub.to = to
	stub.subject = subject
	return stub.err
}

func TestCreateCheckoutSessionRejectsInvalidInput(t *testing.T) {
	service := NewPaymentService(&checkoutStub{url: "https://stripe.test/cs"}, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{})

	tests := []struct {
		name    string
		priceID string
		mode    CheckoutMode
	}{
		{name: "missing price", priceID: "", mode: CheckoutModePayment},
		{name: "invalid mode", priceID: "price_123", mode: "setup"},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			if _, err := service.CreateCheckoutSession(context.Background(), uuid.New(), test.priceID, test.mode, "", ""); !errors.Is(err, ErrInvalidCheckout) {
				t.Fatalf("expected ErrInvalidCheckout, got %v", err)
			}
		})
	}
}

func TestCreateCheckoutSessionReturnsURL(t *testing.T) {
	service := NewPaymentService(&checkoutStub{url: "https://stripe.test/cs"}, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{})

	url, err := service.CreateCheckoutSession(context.Background(), uuid.New(), "price_123", CheckoutModeSubscription, "", "")
	if err != nil {
		t.Fatal(err)
	}
	if url != "https://stripe.test/cs" {
		t.Fatalf("unexpected url: %q", url)
	}
}

func TestCreateCheckoutSessionEnforcesSubscriptionPriceAllowlist(t *testing.T) {
	service := NewPaymentService(&checkoutStub{url: "https://stripe.test/cs"}, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{MonthlyPriceID: "price_monthly", YearlyPriceID: "price_yearly"})

	if _, err := service.CreateCheckoutSession(context.Background(), uuid.New(), "price_other", CheckoutModeSubscription, "", ""); !errors.Is(err, ErrInvalidCheckout) {
		t.Fatalf("expected ErrInvalidCheckout for a price outside the allowlist, got %v", err)
	}

	url, err := service.CreateCheckoutSession(context.Background(), uuid.New(), "price_yearly", CheckoutModeSubscription, "", "")
	if err != nil {
		t.Fatal(err)
	}
	if url != "https://stripe.test/cs" {
		t.Fatalf("unexpected url: %q", url)
	}

	// The allowlist only constrains subscription mode; one-time purchases
	// are unaffected.
	if _, err := service.CreateCheckoutSession(context.Background(), uuid.New(), "price_other", CheckoutModePayment, "", ""); err != nil {
		t.Fatalf("payment mode should not be constrained by the subscription allowlist, got %v", err)
	}
}

func TestCreateCheckoutSessionGeneratesIdempotencyKeyWhenAbsent(t *testing.T) {
	checkout := &checkoutStub{url: "https://stripe.test/cs"}
	service := NewPaymentService(checkout, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{})

	if _, err := service.CreateCheckoutSession(context.Background(), uuid.New(), "price_123", CheckoutModePayment, "", ""); err != nil {
		t.Fatal(err)
	}
	if checkout.idempotencyKey == "" {
		t.Fatal("expected a generated idempotency key when the caller supplied none")
	}
}

func TestCreateCheckoutSessionPassesThroughCallerIdempotencyKey(t *testing.T) {
	checkout := &checkoutStub{url: "https://stripe.test/cs"}
	service := NewPaymentService(checkout, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{})

	if _, err := service.CreateCheckoutSession(context.Background(), uuid.New(), "price_123", CheckoutModePayment, "client-key-1", ""); err != nil {
		t.Fatal(err)
	}
	if checkout.idempotencyKey != "client-key-1" {
		t.Fatalf("expected the caller's idempotency key to pass through, got %q", checkout.idempotencyKey)
	}
}

func TestMembershipPrices(t *testing.T) {
	fetcher := priceFetcherStub{prices: map[string]Price{
		"price_monthly": {ID: "price_monthly", UnitAmount: 1200, Currency: "usd", Interval: "month"},
		"price_yearly":  {ID: "price_yearly", UnitAmount: 12000, Currency: "usd", Interval: "year"},
	}}
	service := NewPaymentService(
		&checkoutStub{}, fetcher, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil,
		MembershipPricing{MonthlyPriceID: "price_monthly", YearlyPriceID: "price_yearly"},
	)

	prices, err := service.MembershipPrices(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if prices.Monthly == nil || prices.Monthly.UnitAmount != 1200 {
		t.Fatalf("unexpected monthly price: %+v", prices.Monthly)
	}
	if prices.Yearly == nil || prices.Yearly.UnitAmount != 12000 {
		t.Fatalf("unexpected yearly price: %+v", prices.Yearly)
	}
}

func TestMembershipPricesEmptyWhenUnconfigured(t *testing.T) {
	service := NewPaymentService(&checkoutStub{}, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{})

	prices, err := service.MembershipPrices(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if prices.Monthly != nil || prices.Yearly != nil {
		t.Fatalf("expected no prices when membership is unconfigured, got %+v", prices)
	}
}

func checkoutCompletedPayload(mode, accountID string) []byte {
	return []byte(fmt.Sprintf(`{
		"id": "cs_test_1",
		"mode": %q,
		"payment_status": "paid",
		"metadata": {"account_id": %q, "price_id": "price_123"},
		"customer": {"id": "cus_123", "object": "customer"},
		"subscription": {"id": "sub_123", "object": "subscription"},
		"customer_details": {"email": "buyer@example.com"}
	}`, mode, accountID))
}

func TestHandleWebhookEventCheckoutCompletedSubscription(t *testing.T) {
	accountID := uuid.New()
	subscriptions := &subscriptionStoreStub{}
	email := &emailStub{}
	service := NewPaymentService(&checkoutStub{}, nil, subscriptions, &purchaseStoreStub{}, email, MembershipPricing{})

	err := service.HandleWebhookEvent(context.Background(), WebhookEvent{
		Type: "checkout.session.completed",
		Raw:  checkoutCompletedPayload("subscription", accountID.String()),
	})
	if err != nil {
		t.Fatal(err)
	}

	if subscriptions.upserted.AccountID != accountID {
		t.Fatalf("subscription was not upserted for the right account: %+v", subscriptions.upserted)
	}
	if subscriptions.upserted.StripeCustomerID != "cus_123" || subscriptions.upserted.StripeSubscriptionID != "sub_123" {
		t.Fatalf("unexpected stripe IDs: %+v", subscriptions.upserted)
	}
	if email.to != "buyer@example.com" {
		t.Fatalf("confirmation email was not sent: %+v", email)
	}
}

func TestHandleWebhookEventCheckoutCompletedPayment(t *testing.T) {
	accountID := uuid.New()
	purchases := &purchaseStoreStub{}
	service := NewPaymentService(&checkoutStub{}, nil, &subscriptionStoreStub{}, purchases, nil, MembershipPricing{})

	err := service.HandleWebhookEvent(context.Background(), WebhookEvent{
		Type: "checkout.session.completed",
		Raw:  checkoutCompletedPayload("payment", accountID.String()),
	})
	if err != nil {
		t.Fatal(err)
	}

	if purchases.upserted.AccountID != accountID || purchases.upserted.StripeCheckoutSessionID != "cs_test_1" {
		t.Fatalf("purchase was not upserted correctly: %+v", purchases.upserted)
	}
}

func TestHandleWebhookEventCheckoutCompletedRejectsMissingAccountID(t *testing.T) {
	service := NewPaymentService(&checkoutStub{}, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{})

	err := service.HandleWebhookEvent(context.Background(), WebhookEvent{
		Type: "checkout.session.completed",
		Raw:  checkoutCompletedPayload("payment", ""),
	})
	if err == nil {
		t.Fatal("expected an error for a missing account_id")
	}
}

func TestHandleWebhookEventSubscriptionUpdated(t *testing.T) {
	accountID := uuid.New()
	subscriptions := &subscriptionStoreStub{}
	service := NewPaymentService(&checkoutStub{}, nil, subscriptions, &purchaseStoreStub{}, nil, MembershipPricing{})

	raw := []byte(fmt.Sprintf(`{
		"id": "sub_123",
		"status": "active",
		"customer": {"id": "cus_123", "object": "customer"},
		"metadata": {"account_id": %q, "price_id": "price_123"},
		"items": {"data": [{"current_period_end": 1700000000}]}
	}`, accountID.String()))

	err := service.HandleWebhookEvent(context.Background(), WebhookEvent{Type: "customer.subscription.updated", Raw: raw})
	if err != nil {
		t.Fatal(err)
	}

	if subscriptions.upserted.Status != "active" || subscriptions.upserted.CurrentPeriodEnd == nil {
		t.Fatalf("unexpected subscription state: %+v", subscriptions.upserted)
	}
}

func TestHandleWebhookEventIgnoresUnhandledTypes(t *testing.T) {
	service := NewPaymentService(&checkoutStub{}, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{})

	if err := service.HandleWebhookEvent(context.Background(), WebhookEvent{Type: "charge.refunded", Raw: []byte(`{}`)}); err != nil {
		t.Fatalf("unhandled event types must be ignored, got %v", err)
	}
}
