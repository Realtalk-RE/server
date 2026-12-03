package payments

import (
	"context"
	"fmt"
	"testing"

	"github.com/google/uuid"
)

type adTopUpStub struct {
	accountID uuid.UUID
	sessionID string
	amount    int64
	calls     int
}

func (stub *adTopUpStub) CreditTopUp(_ context.Context, accountID uuid.UUID, sessionID string, amountCents int64) error {
	stub.accountID, stub.sessionID, stub.amount = accountID, sessionID, amountCents
	stub.calls++
	return nil
}

func adTopUpPayload(accountID, paymentStatus string) []byte {
	return []byte(fmt.Sprintf(`{
		"id": "cs_ad_1",
		"object": "checkout.session",
		"mode": "payment",
		"payment_status": %q,
		"amount_total": 5000,
		"metadata": {"account_id": %q, "kind": "ad_topup"}
	}`, paymentStatus, accountID))
}

func TestAdTopUpCreditsBalanceAndSkipsMembershipPurchase(t *testing.T) {
	accountID := uuid.New()
	credits := &adTopUpStub{}
	purchases := &purchaseStoreStub{}
	service := NewPaymentService(&checkoutStub{}, nil, &subscriptionStoreStub{}, purchases, nil, MembershipPricing{}).WithAdTopUps(credits)

	err := service.HandleWebhookEvent(context.Background(), WebhookEvent{Type: "checkout.session.completed", Raw: adTopUpPayload(accountID.String(), "paid")})
	if err != nil {
		t.Fatal(err)
	}

	if credits.accountID != accountID || credits.sessionID != "cs_ad_1" || credits.amount != 5000 {
		t.Fatalf("credit = %+v", credits)
	}
	if purchases.upserted.StripeCheckoutSessionID != "" {
		t.Fatalf("ad top-up was recorded as a purchase: %+v", purchases.upserted)
	}
}

func TestAdTopUpNotYetPaidDoesNotCredit(t *testing.T) {
	credits := &adTopUpStub{}
	service := NewPaymentService(&checkoutStub{}, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{}).WithAdTopUps(credits)

	err := service.HandleWebhookEvent(context.Background(), WebhookEvent{Type: "checkout.session.completed", Raw: adTopUpPayload(uuid.NewString(), "unpaid")})
	if err != nil || credits.calls != 0 {
		t.Fatalf("error = %v, credit calls = %d", err, credits.calls)
	}
}

func TestAdTopUpWithoutCreditsConfiguredFailsSoStripeRetries(t *testing.T) {
	service := NewPaymentService(&checkoutStub{}, nil, &subscriptionStoreStub{}, &purchaseStoreStub{}, nil, MembershipPricing{})

	err := service.HandleWebhookEvent(context.Background(), WebhookEvent{Type: "checkout.session.completed", Raw: adTopUpPayload(uuid.NewString(), "paid")})
	if err == nil {
		t.Fatal("expected an error so the webhook is retried")
	}
}
