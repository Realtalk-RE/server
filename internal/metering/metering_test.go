package metering

import (
	"context"
	"testing"
	"time"

	"github.com/google/uuid"
)

// memoryStore mirrors PostgresStore's rules in memory.
type memoryStore struct{ uses map[string]map[string]bool }

func (store *memoryStore) Record(_ context.Context, accountID uuid.UUID, kind Kind, item string, period time.Time, limit int, _ uuid.UUID) (bool, int, error) {
	if store.uses == nil {
		store.uses = map[string]map[string]bool{}
	}
	key := accountID.String() + string(kind) + period.Format("2006-01")
	if store.uses[key] == nil {
		store.uses[key] = map[string]bool{}
	}
	items := store.uses[key]
	if items[item] {
		return true, len(items), nil
	}
	if len(items) >= limit {
		return false, len(items), nil
	}
	items[item] = true
	return true, len(items), nil
}

type membership bool

func (m membership) IsMember(context.Context, uuid.UUID) (bool, error) { return bool(m), nil }

func newTestService(member bool, now time.Time) (*Service, *memoryStore) {
	store := &memoryStore{}
	service := NewService(store, membership(member))
	service.now = func() time.Time { return now }
	return service, store
}

func TestSixthArticleIsGated(t *testing.T) {
	service, _ := newTestService(false, time.Date(2026, 11, 12, 0, 0, 0, 0, time.UTC))
	account := uuid.New()
	for i := 1; i <= 5; i++ {
		result, err := service.Use(context.Background(), account, KindArticle, uuid.NewString())
		if err != nil || !result.Allowed || result.Used != i {
			t.Fatalf("article %d: %+v, %v", i, result, err)
		}
	}
	result, _ := service.Use(context.Background(), account, KindArticle, uuid.NewString())
	if result.Allowed || result.Limit != 5 {
		t.Fatalf("6th article: %+v, want gated at 5", result)
	}
}

func TestRereadingAnArticleDoesNotCountTwice(t *testing.T) {
	service, _ := newTestService(false, time.Now())
	account, article := uuid.New(), uuid.NewString()
	for i := 0; i < 3; i++ {
		result, _ := service.Use(context.Background(), account, KindArticle, article)
		if !result.Allowed || result.Used != 1 {
			t.Fatalf("read %d: %+v", i, result)
		}
	}
}

func TestFifthCalculatorRunIsGated(t *testing.T) {
	service, _ := newTestService(false, time.Now())
	account := uuid.New()
	for i := 1; i <= 4; i++ {
		if result, _ := service.Use(context.Background(), account, KindCalculator, uuid.NewString()); !result.Allowed {
			t.Fatalf("run %d gated early", i)
		}
	}
	if result, _ := service.Use(context.Background(), account, KindCalculator, uuid.NewString()); result.Allowed {
		t.Fatal("5th run should be gated")
	}
	// Articles have their own allowance.
	if result, _ := service.Use(context.Background(), account, KindArticle, uuid.NewString()); !result.Allowed {
		t.Fatal("calculator runs must not use up articles")
	}
}

func TestMembersAreNeverCountedOrGated(t *testing.T) {
	service, store := newTestService(true, time.Now())
	account := uuid.New()
	for i := 0; i < 20; i++ {
		if result, _ := service.Use(context.Background(), account, KindArticle, uuid.NewString()); !result.Allowed || !result.Member {
			t.Fatalf("member gated: %+v", result)
		}
	}
	if len(store.uses) != 0 {
		t.Fatal("member uses must not be recorded")
	}
}

func TestCountsResetEachMonth(t *testing.T) {
	store := &memoryStore{}
	service := NewService(store, membership(false))
	account := uuid.New()
	service.now = func() time.Time { return time.Date(2026, 11, 30, 23, 0, 0, 0, time.UTC) }
	for i := 0; i < 5; i++ {
		_, _ = service.Use(context.Background(), account, KindArticle, uuid.NewString())
	}
	service.now = func() time.Time { return time.Date(2026, 12, 1, 0, 30, 0, 0, time.UTC) }
	if result, _ := service.Use(context.Background(), account, KindArticle, uuid.NewString()); !result.Allowed || result.Used != 1 {
		t.Fatalf("December's first article: %+v", result)
	}
}

func TestInvalidUses(t *testing.T) {
	service, _ := newTestService(false, time.Now())
	for _, use := range []struct {
		kind Kind
		item string
	}{{"video", "x"}, {KindArticle, ""}, {KindArticle, string(make([]byte, 256))}} {
		if _, err := service.Use(context.Background(), uuid.New(), use.kind, use.item); err != ErrInvalidUse {
			t.Fatalf("%q/%d: err = %v", use.kind, len(use.item), err)
		}
	}
}
