package metering

import (
	"context"
	"testing"
	"time"

	"github.com/google/uuid"
)

type editorCheck bool

func (check editorCheck) Allowed(context.Context) bool { return bool(check) }

func TestEditorsAreNeverGatedOrCounted(t *testing.T) {
	store := &memoryStore{}
	service := NewService(store, EditorsOrMembers(editorCheck(true), membership(false)))
	service.now = func() time.Time { return time.Date(2026, 11, 12, 0, 0, 0, 0, time.UTC) }
	account := uuid.New()
	for i := 0; i < 8; i++ {
		result, err := service.Use(context.Background(), account, KindArticle, uuid.NewString())
		if err != nil || !result.Allowed || !result.Member {
			t.Fatalf("article %d: %+v, %v", i+1, result, err)
		}
	}
	if len(store.uses) != 0 {
		t.Fatalf("editor views were counted: %v", store.uses)
	}
}

func TestNonEditorsWithoutMembershipStayGated(t *testing.T) {
	service := NewService(&memoryStore{}, EditorsOrMembers(editorCheck(false), membership(false)))
	service.now = func() time.Time { return time.Date(2026, 11, 12, 0, 0, 0, 0, time.UTC) }
	account := uuid.New()
	var last Result
	for i := 0; i < 6; i++ {
		last, _ = service.Use(context.Background(), account, KindArticle, uuid.NewString())
	}
	if last.Allowed || last.Member {
		t.Fatalf("6th article: %+v, want gated", last)
	}
}
