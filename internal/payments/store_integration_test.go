package payments

import (
	"context"
	"errors"
	"fmt"
	"os"
	"sync"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
)

func integrationStore(t *testing.T) (*PostgresSubscriptionStore, uuid.UUID, context.Context) {
	t.Helper()
	databaseURL := os.Getenv("TEST_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("set TEST_DATABASE_URL through go run ./cmd/dev test")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	t.Cleanup(cancel)
	pool, err := pgxpool.New(ctx, databaseURL)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	return NewPostgresSubscriptionStore(pool), newAccount(t, ctx, pool), ctx
}

func newAccount(t *testing.T, ctx context.Context, pool *pgxpool.Pool) uuid.UUID {
	t.Helper()
	id, err := accounts.NewAccountService(accounts.NewPostgresAccountStore(pool)).EnsureAccount(ctx, "clerk-"+uuid.NewString())
	if err != nil {
		t.Fatal(err)
	}
	return id
}

func storedSubscription(account uuid.UUID, stripeID string, status SubscriptionStatus, eventAt *time.Time) Subscription {
	return Subscription{
		ID: uuid.New(), AccountID: account, StripeCustomerID: "cus_" + stripeID,
		StripeSubscriptionID: stripeID, PriceID: "price_m", Status: status, EventAt: eventAt,
	}
}

func upsert(t *testing.T, ctx context.Context, store *PostgresSubscriptionStore, subscriptions ...Subscription) {
	t.Helper()
	for _, subscription := range subscriptions {
		if err := store.UpsertSubscription(ctx, subscription.AccountID.String(), subscription); err != nil {
			t.Fatal(err)
		}
	}
}

func current(t *testing.T, ctx context.Context, store *PostgresSubscriptionStore, account uuid.UUID) Subscription {
	t.Helper()
	subscription, err := store.CurrentSubscription(ctx, account.String(), account)
	if err != nil || subscription == nil {
		t.Fatalf("current = %v, err %v", subscription, err)
	}
	return *subscription
}

func TestPostgresLateCheckoutAndOlderUpdateNeverReviveACancelledSubscription(t *testing.T) {
	store, account, ctx := integrationStore(t)
	id := "sub_" + uuid.NewString()

	upsert(t, ctx, store,
		storedSubscription(account, id, "canceled", at(2000)),
		storedSubscription(account, id, "active", at(1000)),
		storedSubscription(account, id, "active", at(3000)),
		storedSubscription(account, id, "active", nil),
	)

	got := current(t, ctx, store, account)
	if got.Status != "canceled" || !sameTime(got.EventAt, at(2000)) {
		t.Fatalf("got %+v", got)
	}
	member, err := SubscriptionMembership{Reader: store}.IsMember(ctx, account)
	if err != nil || member {
		t.Fatalf("member %v err %v", member, err)
	}
}

func TestPostgresCancellationRoundTripsAndResumeClearsIt(t *testing.T) {
	store, account, ctx := integrationStore(t)
	id := "sub_" + uuid.NewString()
	cancelling := storedSubscription(account, id, "active", at(1000))
	cancelling.CancelAtPeriodEnd, cancelling.CancelAt, cancelling.CurrentPeriodEnd = true, at(1900000000), at(1900000000)
	upsert(t, ctx, store, cancelling)

	got := current(t, ctx, store, account)
	if !got.CancelAtPeriodEnd || !sameTime(got.CancelAt, at(1900000000)) {
		t.Fatalf("got %+v", got)
	}

	resumed := storedSubscription(account, id, "active", at(2000))
	resumed.CurrentPeriodEnd = at(1900000000)
	upsert(t, ctx, store, resumed)

	got = current(t, ctx, store, account)
	if got.CancelAtPeriodEnd || got.CancelAt != nil || !sameTime(got.CurrentPeriodEnd, at(1900000000)) {
		t.Fatalf("got %+v", got)
	}
}

func TestPostgresCurrentSubscriptionRanksLiveStatusesFirst(t *testing.T) {
	tests := []struct {
		first  SubscriptionStatus
		second SubscriptionStatus
	}{
		{first: "active", second: "canceled"},
		{first: "trialing", second: "incomplete_expired"},
		{first: "past_due", second: "canceled"},
		{first: "active", second: "past_due"},
		{first: "past_due", second: "unpaid"},
		{first: "unpaid", second: "incomplete"},
		{first: "incomplete", second: "canceled"},
		{first: "some_future_status", second: "canceled"},
		{first: "active", second: "some_future_status"},
	}
	for _, test := range tests {
		t.Run(fmt.Sprintf("%s over newer %s", test.first, test.second), func(t *testing.T) {
			store, account, ctx := integrationStore(t)
			wanted := storedSubscription(account, "sub_"+uuid.NewString(), test.first, at(1000))
			newer := storedSubscription(account, "sub_"+uuid.NewString(), test.second, at(2000))
			upsert(t, ctx, store, wanted, newer)

			if got := current(t, ctx, store, account); got.StripeSubscriptionID != wanted.StripeSubscriptionID {
				t.Fatalf("current is %s", got.Status)
			}
		})
	}
}

func TestPostgresRenewingSubscriptionOutranksOneScheduledToCancel(t *testing.T) {
	store, account, ctx := integrationStore(t)
	renewing := storedSubscription(account, "sub_"+uuid.NewString(), "active", at(1000))
	cancelling := storedSubscription(account, "sub_"+uuid.NewString(), "active", at(2000))
	cancelling.CancelAt, cancelling.CurrentPeriodEnd = at(1900000000), at(1900000000)
	upsert(t, ctx, store, renewing, cancelling)

	if got := current(t, ctx, store, account); got.StripeSubscriptionID != renewing.StripeSubscriptionID {
		t.Fatalf("the plan that will charge again must be shown, got %+v", got)
	}
}

func TestPostgresMostRecentlyEndedSubscriptionIsShownWhenAllAreTerminal(t *testing.T) {
	store, account, ctx := integrationStore(t)
	older := storedSubscription(account, "sub_"+uuid.NewString(), "canceled", at(1000))
	newer := storedSubscription(account, "sub_"+uuid.NewString(), "canceled", at(2000))
	upsert(t, ctx, store, newer, older)

	if got := current(t, ctx, store, account); got.StripeSubscriptionID != newer.StripeSubscriptionID {
		t.Fatalf("got %+v", got)
	}
}

func TestPostgresConcurrentDeliveriesConvergeOnTheNewestState(t *testing.T) {
	store, account, ctx := integrationStore(t)
	id := "sub_" + uuid.NewString()
	var wg sync.WaitGroup
	for i := range 20 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			status := SubscriptionStatus("active")
			if i == 7 {
				status = "canceled"
			}
			if err := store.UpsertSubscription(ctx, account.String(), storedSubscription(account, id, status, at(int64(1000+i)))); err != nil {
				t.Error(err)
			}
		}()
	}
	wg.Wait()

	if got := current(t, ctx, store, account); got.Status != "canceled" {
		t.Fatalf("got %+v", got)
	}
}

func TestPostgresSubscriptionsAreInvisibleToOtherAccounts(t *testing.T) {
	store, account, ctx := integrationStore(t)
	attacker := newAccount(t, ctx, store.DB)
	id := "sub_" + uuid.NewString()
	upsert(t, ctx, store, storedSubscription(account, id, "active", at(1000)))

	found, err := store.FindSubscription(ctx, attacker.String(), id)
	if err != nil || found != nil {
		t.Fatalf("found %v err %v", found, err)
	}
	if err := store.UpsertSubscription(ctx, attacker.String(), storedSubscription(attacker, id, "canceled", at(2000))); err == nil {
		t.Fatal("another account must not take over a subscription")
	}
	if got := current(t, ctx, store, account); got.Status != "active" {
		t.Fatalf("got %+v", got)
	}
}

func pendingFor(account uuid.UUID, priceID string) PendingCheckout {
	return PendingCheckout{
		AccountID: account, AttemptID: uuid.New(), PriceID: priceID,
		ReturnBaseURL: "https://realtalk.test", ExpiresAt: time.Now().Add(time.Hour).Truncate(time.Second),
	}
}

func TestPostgresConcurrentReservationsShareOneAttempt(t *testing.T) {
	store, account, ctx := integrationStore(t)
	var wg sync.WaitGroup
	var mu sync.Mutex
	attempts := map[uuid.UUID]bool{}
	for range 12 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			pending, err := store.ReservePendingCheckout(ctx, account.String(), pendingFor(account, "price_m"))
			if err != nil {
				t.Error(err)
				return
			}
			mu.Lock()
			defer mu.Unlock()
			attempts[pending.AttemptID] = true
		}()
	}
	wg.Wait()

	if len(attempts) != 1 {
		t.Fatalf("%d attempts, want 1", len(attempts))
	}
}

func TestPostgresPendingCheckoutLifecycle(t *testing.T) {
	store, account, ctx := integrationStore(t)
	actor := account.String()
	first := pendingFor(account, "price_m")
	reserved, err := store.ReservePendingCheckout(ctx, actor, first)
	if err != nil || reserved.AttemptID != first.AttemptID {
		t.Fatalf("reserve %+v %v", reserved, err)
	}

	if saved, err := store.SaveCheckoutSession(ctx, actor, account, uuid.New(), "cs_wrong"); err != nil || saved {
		t.Fatalf("save for unknown attempt: %v %v", saved, err)
	}
	if saved, err := store.SaveCheckoutSession(ctx, actor, account, first.AttemptID, "cs_1"); err != nil || !saved {
		t.Fatalf("save: %v %v", saved, err)
	}
	if err := store.ReleasePendingCheckout(ctx, actor, account, first.AttemptID); err != nil {
		t.Fatal(err)
	}
	kept, err := store.ReservePendingCheckout(ctx, actor, pendingFor(account, "price_y"))
	if err != nil || kept.SessionID != "cs_1" || kept.PriceID != "price_m" || kept.CustomerID != "" || !kept.ExpiresAt.Equal(first.ExpiresAt) {
		t.Fatalf("a saved session must survive release: %+v %v", kept, err)
	}

	next := pendingFor(account, "price_y")
	next.CustomerID = "cus_1"
	if replaced, err := store.ReplacePendingCheckout(ctx, actor, uuid.New(), next); err != nil || replaced {
		t.Fatalf("replace with wrong attempt: %v %v", replaced, err)
	}
	if replaced, err := store.ReplacePendingCheckout(ctx, actor, first.AttemptID, next); err != nil || !replaced {
		t.Fatalf("replace: %v %v", replaced, err)
	}
	got, err := store.ReservePendingCheckout(ctx, actor, pendingFor(account, "price_z"))
	if err != nil || got.AttemptID != next.AttemptID || got.SessionID != "" || got.CustomerID != "cus_1" {
		t.Fatalf("after replace: %+v %v", got, err)
	}

	if err := store.ReleasePendingCheckout(ctx, actor, account, next.AttemptID); err != nil {
		t.Fatal(err)
	}
	last := pendingFor(account, "price_z")
	if got, err := store.ReservePendingCheckout(ctx, actor, last); err != nil || got.AttemptID != last.AttemptID {
		t.Fatalf("after release: %+v %v", got, err)
	}
}

func TestPostgresPendingCheckoutsAreInvisibleToOtherAccounts(t *testing.T) {
	store, account, ctx := integrationStore(t)
	attacker := newAccount(t, ctx, store.DB)
	victim := pendingFor(account, "price_m")
	if _, err := store.ReservePendingCheckout(ctx, account.String(), victim); err != nil {
		t.Fatal(err)
	}

	if _, err := store.ReservePendingCheckout(ctx, attacker.String(), pendingFor(account, "price_y")); err == nil {
		t.Fatal("reserving for another account must fail")
	}
	if replaced, err := store.ReplacePendingCheckout(ctx, attacker.String(), victim.AttemptID, pendingFor(account, "price_y")); err != nil || replaced {
		t.Fatalf("replace across accounts: %v %v", replaced, err)
	}
	if err := store.ReleasePendingCheckout(ctx, attacker.String(), account, victim.AttemptID); err != nil {
		t.Fatal(err)
	}
	got, err := store.ReservePendingCheckout(ctx, account.String(), pendingFor(account, "price_y"))
	if err != nil || got.AttemptID != victim.AttemptID {
		t.Fatalf("victim slot changed: %+v %v", got, err)
	}
}

func TestPostgresConcurrentCheckoutsCreateOnePayableSession(t *testing.T) {
	store, account, ctx := integrationStore(t)
	checkout := &checkoutStub{}
	service := NewPaymentService(checkout, nil, store, NewPostgresPurchaseStore(store.DB), nil, MembershipPricing{})

	var wg sync.WaitGroup
	for range 12 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, err := service.CreateCheckoutSession(ctx, account, "price_m", CheckoutModeSubscription, "", "https://realtalk.test")
			if err != nil && !errors.Is(err, ErrCheckoutInProgress) {
				t.Error(err)
			}
		}()
	}
	wg.Wait()

	if open := checkout.openSessions(); open != 1 {
		t.Fatalf("%d payable sessions, want 1", open)
	}
}
