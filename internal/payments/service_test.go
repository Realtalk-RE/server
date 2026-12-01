package payments

import (
	"context"
	"errors"
	"fmt"
	"slices"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
)

type checkoutStub struct {
	url            string
	err            error
	idempotencyKey string

	mu         sync.Mutex
	requests   []CheckoutRequest
	sessions   map[string]CheckoutSession
	byKey      map[string]string
	expired    []string
	fetchErr   error
	expireErr  error
	beforeSend func(CheckoutRequest) error

	beforeExpire func(string)
}

func (stub *checkoutStub) CreateCheckoutSession(_ context.Context, request CheckoutRequest) (CheckoutSession, error) {
	if stub.beforeSend != nil {
		if err := stub.beforeSend(request); err != nil {
			return CheckoutSession{}, err
		}
	}
	stub.mu.Lock()
	defer stub.mu.Unlock()
	stub.idempotencyKey = request.IdempotencyKey
	stub.requests = append(stub.requests, request)
	if stub.err != nil {
		return CheckoutSession{}, stub.err
	}
	if id, ok := stub.byKey[request.IdempotencyKey]; ok {
		return stub.sessions[id], nil
	}
	if stub.sessions == nil {
		stub.sessions, stub.byKey = map[string]CheckoutSession{}, map[string]string{}
	}
	id := fmt.Sprintf("cs_%d", len(stub.sessions)+1)
	url := stub.url
	if url == "" {
		url = "https://stripe.test/" + id
	}
	session := CheckoutSession{ID: id, URL: url, Status: CheckoutSessionOpen}
	stub.sessions[id], stub.byKey[request.IdempotencyKey] = session, id
	return session, nil
}

func (stub *checkoutStub) FetchCheckoutSession(_ context.Context, sessionID string) (CheckoutSession, error) {
	stub.mu.Lock()
	defer stub.mu.Unlock()
	if stub.fetchErr != nil {
		return CheckoutSession{}, stub.fetchErr
	}
	return stub.sessions[sessionID], nil
}

func (stub *checkoutStub) ExpireCheckoutSession(_ context.Context, sessionID string) error {
	if stub.beforeExpire != nil {
		stub.beforeExpire(sessionID)
	}
	stub.mu.Lock()
	defer stub.mu.Unlock()
	if stub.expireErr != nil {
		return stub.expireErr
	}
	session := stub.sessions[sessionID]
	if session.Status != CheckoutSessionOpen {
		return errors.New("session is not open")
	}
	session.Status = CheckoutSessionExpired
	stub.sessions[sessionID] = session
	stub.expired = append(stub.expired, sessionID)
	return nil
}

func (stub *checkoutStub) complete(sessionID, subscriptionID string) {
	stub.mu.Lock()
	defer stub.mu.Unlock()
	session := stub.sessions[sessionID]
	session.Status, session.SubscriptionID = CheckoutSessionComplete, subscriptionID
	stub.sessions[sessionID] = session
}

func (stub *checkoutStub) openSessions() int {
	stub.mu.Lock()
	defer stub.mu.Unlock()
	open := 0
	for _, session := range stub.sessions {
		if session.Status == CheckoutSessionOpen {
			open++
		}
	}
	return open
}

type subscriptionStoreStub struct {
	upserted Subscription
	err      error

	mu      sync.Mutex
	current *Subscription
	readErr error
	found   map[string]Subscription
	pending map[uuid.UUID]PendingCheckout
	saveErr error
}

func (stub *subscriptionStoreStub) UpsertSubscription(_ context.Context, _ string, subscription Subscription) error {
	stub.upserted = subscription
	return stub.err
}

func (stub *subscriptionStoreStub) CurrentSubscription(context.Context, string, uuid.UUID) (*Subscription, error) {
	return stub.current, stub.readErr
}

func (stub *subscriptionStoreStub) FindSubscription(_ context.Context, _ string, stripeSubscriptionID string) (*Subscription, error) {
	if subscription, ok := stub.found[stripeSubscriptionID]; ok {
		return &subscription, nil
	}
	return nil, nil
}

func (stub *subscriptionStoreStub) ReservePendingCheckout(_ context.Context, _ string, proposed PendingCheckout) (PendingCheckout, error) {
	stub.mu.Lock()
	defer stub.mu.Unlock()
	if existing, ok := stub.pending[proposed.AccountID]; ok {
		return existing, nil
	}
	if stub.pending == nil {
		stub.pending = map[uuid.UUID]PendingCheckout{}
	}
	stub.pending[proposed.AccountID] = proposed
	return proposed, nil
}

func (stub *subscriptionStoreStub) ReplacePendingCheckout(_ context.Context, _ string, staleAttemptID uuid.UUID, next PendingCheckout) (bool, error) {
	stub.mu.Lock()
	defer stub.mu.Unlock()
	if stub.pending[next.AccountID].AttemptID != staleAttemptID {
		return false, nil
	}
	stub.pending[next.AccountID] = next
	return true, nil
}

func (stub *subscriptionStoreStub) SaveCheckoutSession(_ context.Context, _ string, accountID, attemptID uuid.UUID, sessionID string) (bool, error) {
	stub.mu.Lock()
	defer stub.mu.Unlock()
	if stub.saveErr != nil {
		return false, stub.saveErr
	}
	pending, ok := stub.pending[accountID]
	if !ok || pending.AttemptID != attemptID {
		return false, nil
	}
	pending.SessionID = sessionID
	stub.pending[accountID] = pending
	return true, nil
}

func (stub *subscriptionStoreStub) ReleasePendingCheckout(_ context.Context, _ string, accountID, attemptID uuid.UUID) error {
	stub.mu.Lock()
	defer stub.mu.Unlock()
	if pending, ok := stub.pending[accountID]; ok && pending.AttemptID == attemptID && pending.SessionID == "" {
		delete(stub.pending, accountID)
	}
	return nil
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

type checkoutFixture struct {
	service  *PaymentService
	checkout *checkoutStub
	store    *subscriptionStoreStub
	account  uuid.UUID
	clock    time.Time
}

func newCheckoutFixture() *checkoutFixture {
	fixture := &checkoutFixture{
		checkout: &checkoutStub{},
		store:    &subscriptionStoreStub{},
		account:  uuid.New(),
		clock:    time.Date(2026, 3, 1, 12, 0, 0, 0, time.UTC),
	}
	fixture.service = NewPaymentService(fixture.checkout, nil, fixture.store, &purchaseStoreStub{}, nil, MembershipPricing{})
	fixture.service.now = func() time.Time { return fixture.clock }
	return fixture
}

func (fixture *checkoutFixture) subscribe(priceID string) (string, error) {
	return fixture.service.CreateCheckoutSession(context.Background(), fixture.account, priceID, CheckoutModeSubscription, "", "https://realtalk.test")
}

func (fixture *checkoutFixture) mustSubscribe(t *testing.T, priceID string) string {
	t.Helper()
	url, err := fixture.subscribe(priceID)
	if err != nil {
		t.Fatal(err)
	}
	return url
}

func TestSubscriptionCheckoutWithNonTerminalSubscriptionIsRefused(t *testing.T) {
	for _, status := range []SubscriptionStatus{"active", "trialing", "past_due", "unpaid", "paused", "incomplete", "some_future_status"} {
		t.Run(string(status), func(t *testing.T) {
			fixture := newCheckoutFixture()
			fixture.store.current = &Subscription{Status: status, StripeCustomerID: "cus_1"}

			if _, err := fixture.subscribe("price_m"); !errors.Is(err, ErrAlreadySubscribed) {
				t.Fatalf("got %v, want ErrAlreadySubscribed", err)
			}
			if len(fixture.checkout.requests) != 0 {
				t.Fatalf("no Stripe session may be created, got %d", len(fixture.checkout.requests))
			}
		})
	}
}

func TestSubscriptionCheckoutScheduledToCancelIsStillRefused(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.store.current = &Subscription{Status: "active", CancelAtPeriodEnd: true}

	if _, err := fixture.subscribe("price_m"); !errors.Is(err, ErrAlreadySubscribed) {
		t.Fatalf("got %v, want ErrAlreadySubscribed", err)
	}
}

func TestResubscribeAfterTerminalSubscriptionReusesStripeCustomer(t *testing.T) {
	for _, status := range []SubscriptionStatus{"canceled", "incomplete_expired"} {
		t.Run(string(status), func(t *testing.T) {
			fixture := newCheckoutFixture()
			fixture.store.current = &Subscription{Status: status, StripeCustomerID: "cus_kept"}

			fixture.mustSubscribe(t, "price_m")

			if got := fixture.checkout.requests[0].CustomerID; got != "cus_kept" {
				t.Fatalf("customer = %q, want cus_kept", got)
			}
		})
	}
}

func TestOneTimePaymentBySubscriberIsAllowedAndReusesStripeCustomer(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.store.current = &Subscription{Status: "active", StripeCustomerID: "cus_kept"}

	if _, err := fixture.service.CreateCheckoutSession(context.Background(), fixture.account, "price_once", CheckoutModePayment, "", ""); err != nil {
		t.Fatal(err)
	}
	if got := fixture.checkout.requests[0].CustomerID; got != "cus_kept" {
		t.Fatalf("customer = %q, want cus_kept", got)
	}
	if len(fixture.store.pending) != 0 {
		t.Fatal("one-time payments must not hold the subscription checkout slot")
	}
}

func TestCheckoutFailsClosedWhenSubscriptionCannotBeRead(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.store.readErr = errors.New("database down")

	if _, err := fixture.subscribe("price_m"); err == nil {
		t.Fatal("expected an error")
	}
	if len(fixture.checkout.requests) != 0 {
		t.Fatal("no Stripe session may be created when billing state is unknown")
	}
}

func TestRepeatedCheckoutReturnsTheSameOpenSession(t *testing.T) {
	fixture := newCheckoutFixture()
	first := fixture.mustSubscribe(t, "price_m")
	second := fixture.mustSubscribe(t, "price_m")

	if first != second || fixture.checkout.openSessions() != 1 {
		t.Fatalf("first %q second %q open %d", first, second, fixture.checkout.openSessions())
	}
}

func TestSwitchingPriceExpiresTheEarlierSession(t *testing.T) {
	fixture := newCheckoutFixture()
	monthly := fixture.mustSubscribe(t, "price_m")
	yearly := fixture.mustSubscribe(t, "price_y")

	if monthly == yearly {
		t.Fatal("a different price needs a different session")
	}
	if !slices.Equal(fixture.checkout.expired, []string{"cs_1"}) || fixture.checkout.openSessions() != 1 {
		t.Fatalf("expired %v open %d", fixture.checkout.expired, fixture.checkout.openSessions())
	}
}

func TestSwitchingPriceStopsWhenTheEarlierSessionCannotBeExpired(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.mustSubscribe(t, "price_m")
	fixture.checkout.expireErr = errors.New("stripe down")

	if _, err := fixture.subscribe("price_y"); err == nil {
		t.Fatal("expected an error")
	}
	if len(fixture.checkout.requests) != 1 {
		t.Fatalf("a second payable session was created: %d requests", len(fixture.checkout.requests))
	}
}

func TestLosingTheRaceToExpireASessionAsksTheMemberToRetry(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.mustSubscribe(t, "price_m")
	fixture.checkout.beforeExpire = func(sessionID string) {
		fixture.checkout.complete(sessionID, "sub_new")
	}

	if _, err := fixture.subscribe("price_y"); !errors.Is(err, ErrCheckoutInProgress) {
		t.Fatalf("got %v, want ErrCheckoutInProgress", err)
	}
	if len(fixture.checkout.requests) != 1 {
		t.Fatalf("requests = %d, want 1", len(fixture.checkout.requests))
	}
	if _, err := fixture.subscribe("price_y"); !errors.Is(err, ErrAlreadySubscribed) {
		t.Fatalf("retry got %v, want ErrAlreadySubscribed", err)
	}
}

func TestPaidCheckoutBeforeItsWebhookArrivesBlocksASecondCharge(t *testing.T) {
	for _, price := range []string{"price_m", "price_y"} {
		t.Run(price, func(t *testing.T) {
			fixture := newCheckoutFixture()
			fixture.mustSubscribe(t, "price_m")
			fixture.checkout.complete("cs_1", "sub_new")
			fixture.clock = fixture.clock.Add(72 * time.Hour)

			if _, err := fixture.subscribe(price); !errors.Is(err, ErrAlreadySubscribed) {
				t.Fatalf("got %v, want ErrAlreadySubscribed", err)
			}
			if len(fixture.checkout.requests) != 1 {
				t.Fatalf("requests = %d, want 1", len(fixture.checkout.requests))
			}
		})
	}
}

func TestResubscribeAfterAPaidCheckoutWasCancelledStartsANewSession(t *testing.T) {
	fixture := newCheckoutFixture()
	first := fixture.mustSubscribe(t, "price_m")
	fixture.checkout.complete("cs_1", "sub_old")
	cancelled := Subscription{StripeSubscriptionID: "sub_old", StripeCustomerID: "cus_1", Status: "canceled"}
	fixture.store.current = &cancelled
	fixture.store.found = map[string]Subscription{"sub_old": cancelled}

	second := fixture.mustSubscribe(t, "price_m")

	if first == second {
		t.Fatal("the completed session must not be reused")
	}
	if got := fixture.checkout.requests[1].CustomerID; got != "cus_1" {
		t.Fatalf("customer = %q, want cus_1", got)
	}
}

func TestExpiredSessionIsReplaced(t *testing.T) {
	fixture := newCheckoutFixture()
	first := fixture.mustSubscribe(t, "price_m")
	if err := fixture.checkout.ExpireCheckoutSession(context.Background(), "cs_1"); err != nil {
		t.Fatal(err)
	}

	if second := fixture.mustSubscribe(t, "price_m"); first == second {
		t.Fatal("an expired session must not be reused")
	}
}

func TestCheckoutFailsClosedWhenTheEarlierSessionCannotBeRead(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.mustSubscribe(t, "price_m")
	fixture.checkout.fetchErr = errors.New("stripe down")

	if _, err := fixture.subscribe("price_m"); err == nil {
		t.Fatal("expected an error")
	}
	if len(fixture.checkout.requests) != 1 {
		t.Fatalf("requests = %d, want 1", len(fixture.checkout.requests))
	}
}

func TestFailedStripeCallReleasesTheCheckoutSlot(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.checkout.err = errors.New("stripe down")
	if _, err := fixture.subscribe("price_m"); err == nil {
		t.Fatal("expected an error")
	}
	fixture.checkout.err = nil

	fixture.mustSubscribe(t, "price_y")
}

func TestUnsavedSessionIsNeverHandedOut(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.store.saveErr = errors.New("database down")

	url, err := fixture.subscribe("price_m")

	if err == nil || url != "" {
		t.Fatalf("url %q err %v, want no URL and an error", url, err)
	}
}

func TestAbandonedAttemptIsRetriedWithTheSameIdempotencyKeyAndParameters(t *testing.T) {
	fixture := newCheckoutFixture()
	abandoned := PendingCheckout{
		AccountID: fixture.account, AttemptID: uuid.New(), PriceID: "price_m",
		ReturnBaseURL: "https://realtalk.test", ExpiresAt: fixture.clock.Add(45 * time.Minute),
	}
	fixture.store.pending = map[uuid.UUID]PendingCheckout{fixture.account: abandoned}

	fixture.mustSubscribe(t, "price_m")

	request := fixture.checkout.requests[0]
	if request.IdempotencyKey != "checkout-"+abandoned.AttemptID.String() || !request.ExpiresAt.Equal(abandoned.ExpiresAt) {
		t.Fatalf("request = %+v", request)
	}
}

func TestAbandonedAttemptTooCloseToExpiryIsReplaced(t *testing.T) {
	fixture := newCheckoutFixture()
	abandoned := PendingCheckout{
		AccountID: fixture.account, AttemptID: uuid.New(), PriceID: "price_m",
		ReturnBaseURL: "https://realtalk.test", ExpiresAt: fixture.clock.Add(29 * time.Minute),
	}
	fixture.store.pending = map[uuid.UUID]PendingCheckout{fixture.account: abandoned}

	fixture.mustSubscribe(t, "price_y")

	request := fixture.checkout.requests[0]
	if request.IdempotencyKey == "checkout-"+abandoned.AttemptID.String() || request.ExpiresAt.Sub(fixture.clock) != time.Hour {
		t.Fatalf("request = %+v", request)
	}
}

func TestDifferentPriceWhileAnotherCheckoutIsStartingIsRefused(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.store.pending = map[uuid.UUID]PendingCheckout{fixture.account: {
		AccountID: fixture.account, AttemptID: uuid.New(), PriceID: "price_m",
		ReturnBaseURL: "https://realtalk.test", ExpiresAt: fixture.clock.Add(time.Hour),
	}}

	if _, err := fixture.subscribe("price_y"); !errors.Is(err, ErrCheckoutInProgress) {
		t.Fatalf("got %v, want ErrCheckoutInProgress", err)
	}
	if len(fixture.checkout.requests) != 0 {
		t.Fatal("no Stripe session may be created")
	}
}

func TestDuplicateInFlightRequestKeepsTheCheckoutSlot(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.checkout.err = ErrCheckoutInProgress

	if _, err := fixture.subscribe("price_m"); !errors.Is(err, ErrCheckoutInProgress) {
		t.Fatalf("got %v, want ErrCheckoutInProgress", err)
	}
	if len(fixture.store.pending) != 1 {
		t.Fatal("the slot belongs to the request still in flight")
	}
}

func TestSessionCreatedForAReplacedAttemptIsExpired(t *testing.T) {
	fixture := newCheckoutFixture()
	fixture.checkout.beforeSend = func(CheckoutRequest) error {
		fixture.store.mu.Lock()
		defer fixture.store.mu.Unlock()
		pending := fixture.store.pending[fixture.account]
		pending.AttemptID = uuid.New()
		fixture.store.pending[fixture.account] = pending
		return nil
	}

	if _, err := fixture.subscribe("price_m"); !errors.Is(err, ErrCheckoutInProgress) {
		t.Fatalf("got %v, want ErrCheckoutInProgress", err)
	}
	if fixture.checkout.openSessions() != 0 {
		t.Fatal("an orphaned session must not stay payable")
	}
}

func TestConcurrentCheckoutsNeverLeaveTwoPayableSessions(t *testing.T) {
	fixture := newCheckoutFixture()
	var wg sync.WaitGroup
	for i := range 40 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, err := fixture.subscribe([]string{"price_m", "price_y"}[i%2])
			if err != nil && !errors.Is(err, ErrCheckoutInProgress) {
				t.Error(err)
			}
		}()
	}
	wg.Wait()

	if open := fixture.checkout.openSessions(); open > 1 {
		t.Fatalf("%d payable sessions", open)
	}
}

func subscriptionPayload(accountID uuid.UUID, status, items string) []byte {
	return []byte(fmt.Sprintf(`{
		"id": "sub_123",
		"status": %q,
		"customer": "cus_123",
		"metadata": {"account_id": %q, "price_id": "price_from_metadata"}%s
	}`, status, accountID.String(), items))
}

func handledSubscription(t *testing.T, eventType string, raw []byte, createdAt time.Time) Subscription {
	t.Helper()
	store := &subscriptionStoreStub{}
	service := NewPaymentService(&checkoutStub{}, nil, store, &purchaseStoreStub{}, nil, MembershipPricing{})
	if err := service.HandleWebhookEvent(context.Background(), WebhookEvent{Type: eventType, Raw: raw, CreatedAt: createdAt}); err != nil {
		t.Fatal(err)
	}
	return store.upserted
}

func TestSubscriptionItemPriceWinsOverStaleCheckoutMetadata(t *testing.T) {
	tests := []struct {
		name  string
		items string
		want  string
	}{
		{name: "price object", items: `, "items": {"data": [{"price": {"id": "price_switched"}}]}`, want: "price_switched"},
		{name: "price id string", items: `, "items": {"data": [{"price": "price_switched"}]}`, want: "price_switched"},
		{name: "no items object", items: ``, want: "price_from_metadata"},
		{name: "empty item list", items: `, "items": {"data": []}`, want: "price_from_metadata"},
		{name: "item without price", items: `, "items": {"data": [{}]}`, want: "price_from_metadata"},
		{name: "null item", items: `, "items": {"data": [null]}`, want: "price_from_metadata"},
		{name: "empty price id", items: `, "items": {"data": [{"price": {"id": ""}}]}`, want: "price_from_metadata"},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			got := handledSubscription(t, "customer.subscription.updated", subscriptionPayload(uuid.New(), "active", test.items), time.Unix(100, 0))
			if got.PriceID != test.want {
				t.Fatalf("price = %q, want %q", got.PriceID, test.want)
			}
		})
	}
}

func TestMissingPeriodEndIsNotStoredAsTheYear1970(t *testing.T) {
	got := handledSubscription(t, "customer.subscription.updated", subscriptionPayload(uuid.New(), "active", `, "items": {"data": [{}]}`), time.Unix(100, 0))
	if got.CurrentPeriodEnd != nil {
		t.Fatalf("period end = %v, want nil", got.CurrentPeriodEnd)
	}
}

func TestScheduledCancellationIsRead(t *testing.T) {
	cancelAt := time.Unix(1800000000, 0).UTC()
	got := handledSubscription(t, "customer.subscription.updated",
		subscriptionPayload(uuid.New(), "active", `, "cancel_at_period_end": true, "cancel_at": 1800000000`), time.Unix(100, 0))

	if !got.CancelAtPeriodEnd || got.CancelAt == nil || !got.CancelAt.Equal(cancelAt) {
		t.Fatalf("got %+v", got)
	}
}

func TestResumedSubscriptionClearsTheCancellation(t *testing.T) {
	got := handledSubscription(t, "customer.subscription.updated",
		subscriptionPayload(uuid.New(), "active", `, "cancel_at_period_end": false, "cancel_at": null`), time.Unix(100, 0))

	if got.CancelAtPeriodEnd || got.CancelAt != nil {
		t.Fatalf("got %+v", got)
	}
}

func TestSubscriptionEventsCarryTheStripeEventTime(t *testing.T) {
	createdAt := time.Unix(1750000000, 0).UTC()
	for _, eventType := range []string{"customer.subscription.created", "customer.subscription.updated", "customer.subscription.deleted"} {
		t.Run(eventType, func(t *testing.T) {
			got := handledSubscription(t, eventType, subscriptionPayload(uuid.New(), "canceled", ``), createdAt)
			if got.EventAt == nil || !got.EventAt.Equal(createdAt) {
				t.Fatalf("event time = %v", got.EventAt)
			}
		})
	}
}

func TestCheckoutCompletionIsOnlyAProvisionalSnapshot(t *testing.T) {
	tests := []struct {
		paymentStatus string
		want          SubscriptionStatus
	}{
		{paymentStatus: "paid", want: "active"},
		{paymentStatus: "no_payment_required", want: "active"},
		{paymentStatus: "unpaid", want: "incomplete"},
	}
	for _, test := range tests {
		t.Run(test.paymentStatus, func(t *testing.T) {
			raw := []byte(fmt.Sprintf(`{"id": "cs_1", "mode": "subscription", "payment_status": %q,
				"metadata": {"account_id": %q, "price_id": "price_123"}, "customer": "cus_123", "subscription": "sub_123"}`,
				test.paymentStatus, uuid.NewString()))

			got := handledSubscription(t, "checkout.session.completed", raw, time.Unix(9999999999, 0))

			if got.Status != test.want || got.EventAt != nil || got.PriceID != "price_123" {
				t.Fatalf("got %+v", got)
			}
		})
	}
}

func TestCheckoutCompletionPrefersAnExpandedSubscriptionItemPrice(t *testing.T) {
	raw := []byte(fmt.Sprintf(`{"id": "cs_1", "mode": "subscription", "payment_status": "paid",
		"metadata": {"account_id": %q, "price_id": "price_stale"}, "customer": "cus_123",
		"subscription": {"id": "sub_123", "items": {"data": [{"price": {"id": "price_item"}}]}}}`, uuid.NewString()))

	if got := handledSubscription(t, "checkout.session.completed", raw, time.Time{}); got.PriceID != "price_item" {
		t.Fatalf("price = %q", got.PriceID)
	}
}

func at(seconds int64) *time.Time {
	moment := time.Unix(seconds, 0).UTC()
	return &moment
}

func permutations(events []Subscription) [][]Subscription {
	if len(events) <= 1 {
		return [][]Subscription{slices.Clone(events)}
	}
	var all [][]Subscription
	for index, first := range events {
		rest := slices.Delete(slices.Clone(events), index, index+1)
		for _, tail := range permutations(rest) {
			all = append(all, append([]Subscription{first}, tail...))
		}
	}
	return all
}

func replay(events []Subscription) Subscription {
	state := events[0]
	for _, event := range events[1:] {
		state, _ = mergeSubscription(state, event)
	}
	return state
}

func TestDeliveryOrderNeverChangesTheFinalState(t *testing.T) {
	checkout := Subscription{Status: "active", PriceID: "price_checkout"}
	tests := []struct {
		name   string
		events []Subscription
		want   Subscription
	}{
		{
			name: "late checkout and older update after cancellation",
			events: []Subscription{
				checkout,
				{Status: "active", PriceID: "price_a", EventAt: at(10), CurrentPeriodEnd: at(500)},
				{Status: "canceled", PriceID: "price_a", EventAt: at(20), CurrentPeriodEnd: at(500)},
			},
			want: Subscription{Status: "canceled", PriceID: "price_a", EventAt: at(20), CurrentPeriodEnd: at(500)},
		},
		{
			name: "cancellation beats a non terminal event stamped later",
			events: []Subscription{
				{Status: "canceled", PriceID: "price_a", EventAt: at(20)},
				{Status: "active", PriceID: "price_a", EventAt: at(30)},
			},
			want: Subscription{Status: "canceled", PriceID: "price_a", EventAt: at(20)},
		},
		{
			name: "newest of two updates wins",
			events: []Subscription{
				checkout,
				{Status: "active", PriceID: "price_a", EventAt: at(10), CancelAtPeriodEnd: true, CancelAt: at(500)},
				{Status: "active", PriceID: "price_b", EventAt: at(20)},
			},
			want: Subscription{Status: "active", PriceID: "price_b", EventAt: at(20)},
		},
		{
			name: "same second creation and activation",
			events: []Subscription{
				{Status: "incomplete", PriceID: "price_a", EventAt: at(10)},
				{Status: "active", PriceID: "price_a", EventAt: at(10)},
			},
			want: Subscription{Status: "active", PriceID: "price_a", EventAt: at(10)},
		},
		{
			name: "same second cancel toggle shows it will renew",
			events: []Subscription{
				{Status: "active", PriceID: "price_a", EventAt: at(10), CancelAtPeriodEnd: true, CancelAt: at(500)},
				{Status: "active", PriceID: "price_a", EventAt: at(10)},
			},
			want: Subscription{Status: "active", PriceID: "price_a", EventAt: at(10)},
		},
		{
			name: "same second price change",
			events: []Subscription{
				{Status: "active", PriceID: "price_a", EventAt: at(10)},
				{Status: "active", PriceID: "price_b", EventAt: at(10)},
			},
			want: Subscription{Status: "active", PriceID: "price_b", EventAt: at(10)},
		},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			for _, order := range permutations(test.events) {
				got := replay(order)
				if got.Status != test.want.Status || got.PriceID != test.want.PriceID ||
					got.CancelAtPeriodEnd != test.want.CancelAtPeriodEnd || !sameTime(got.CancelAt, test.want.CancelAt) ||
					!sameTime(got.EventAt, test.want.EventAt) || !sameTime(got.CurrentPeriodEnd, test.want.CurrentPeriodEnd) {
					t.Fatalf("order %+v ended as %+v, want %+v", order, got, test.want)
				}
			}
		})
	}
}

func sameTime(a, b *time.Time) bool {
	if a == nil || b == nil {
		return a == b
	}
	return a.Equal(*b)
}

func TestLegacyCancelledRowIsNeverRevived(t *testing.T) {
	legacy := Subscription{Status: "canceled", PriceID: "price_a"}
	if got, changed := mergeSubscription(legacy, Subscription{Status: "active", PriceID: "price_a", EventAt: at(10)}); changed {
		t.Fatalf("revived: %+v", got)
	}
}

func TestLegacyLiveRowAcceptsAnySubscriptionEventButNotALateCheckout(t *testing.T) {
	legacy := Subscription{Status: "past_due", PriceID: "price_a"}
	if got, changed := mergeSubscription(legacy, Subscription{Status: "active", PriceID: "price_x"}); changed {
		t.Fatalf("late checkout overwrote: %+v", got)
	}
	if _, changed := mergeSubscription(legacy, Subscription{Status: "active", PriceID: "price_a", EventAt: at(10)}); !changed {
		t.Fatal("a subscription event must update a row with no event time")
	}
}

func TestSubscriptionCheckoutNamesASubscriptionThatNeedsAttention(t *testing.T) {
	tests := map[SubscriptionStatus]bool{
		"active": false, "trialing": false, "past_due": false,
		"unpaid": true, "paused": true, "incomplete": true, "some_future_status": true,
	}
	for status, needsAttention := range tests {
		t.Run(string(status), func(t *testing.T) {
			fixture := newCheckoutFixture()
			fixture.store.current = &Subscription{Status: status}

			_, err := fixture.subscribe("price_m")

			if got := errors.Is(err, ErrSubscriptionNeedsAttention); got != needsAttention {
				t.Fatalf("needs attention = %v from %v, want %v", got, err, needsAttention)
			}
		})
	}
}
