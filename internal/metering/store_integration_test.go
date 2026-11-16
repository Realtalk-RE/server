package metering

import (
	"context"
	"os"
	"sync"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
)

func integrationStore(t *testing.T) (*PostgresStore, *pgxpool.Pool, context.Context) {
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
	return NewPostgresStore(pool), pool, ctx
}

func newAccount(t *testing.T, ctx context.Context, pool *pgxpool.Pool) uuid.UUID {
	t.Helper()
	id, err := accounts.NewAccountService(accounts.NewPostgresAccountStore(pool)).EnsureAccount(ctx, "clerk-"+uuid.NewString())
	if err != nil {
		t.Fatal(err)
	}
	return id
}

func TestPostgresStoreMetersPerAccountAndMonth(t *testing.T) {
	store, pool, ctx := integrationStore(t)
	account := newAccount(t, ctx, pool)
	period := Period(time.Now())

	for i := 1; i <= 5; i++ {
		allowed, used, err := store.Record(ctx, account, KindArticle, uuid.NewString(), period, 5, uuid.New())
		if err != nil || !allowed || used != i {
			t.Fatalf("use %d: allowed=%v used=%d err=%v", i, allowed, used, err)
		}
	}
	if allowed, used, err := store.Record(ctx, account, KindArticle, uuid.NewString(), period, 5, uuid.New()); err != nil || allowed || used != 5 {
		t.Fatalf("6th: allowed=%v used=%d err=%v", allowed, used, err)
	}

	// Another account's count is its own (and RLS hides the first account's rows).
	other := newAccount(t, ctx, pool)
	if allowed, used, err := store.Record(ctx, other, KindArticle, uuid.NewString(), period, 5, uuid.New()); err != nil || !allowed || used != 1 {
		t.Fatalf("other account: allowed=%v used=%d err=%v", allowed, used, err)
	}

	// Next month starts over.
	next := period.AddDate(0, 1, 0)
	if allowed, used, err := store.Record(ctx, account, KindArticle, uuid.NewString(), next, 5, uuid.New()); err != nil || !allowed || used != 1 {
		t.Fatalf("next month: allowed=%v used=%d err=%v", allowed, used, err)
	}
}

func TestPostgresStoreConcurrentUsesNeverPassTheLimit(t *testing.T) {
	store, pool, ctx := integrationStore(t)
	account := newAccount(t, ctx, pool)
	period := Period(time.Now())

	var wg sync.WaitGroup
	var mu sync.Mutex
	allowedCount := 0
	for i := 0; i < 12; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			allowed, _, err := store.Record(ctx, account, KindCalculator, uuid.NewString(), period, 4, uuid.New())
			if err != nil {
				t.Error(err)
				return
			}
			if allowed {
				mu.Lock()
				allowedCount++
				mu.Unlock()
			}
		}()
	}
	wg.Wait()
	if allowedCount != 4 {
		t.Fatalf("%d concurrent runs allowed, want exactly 4", allowedCount)
	}
}
