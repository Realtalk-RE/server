package notifications

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

type fakePreferenceStore struct {
	on          bool
	savedClerk  string
	savedAnswer bool
}

func (fake *fakePreferenceStore) ArticleEmails(context.Context, uuid.UUID) (bool, error) {
	return fake.on, nil
}

func (fake *fakePreferenceStore) SetArticleEmails(_ context.Context, _ uuid.UUID, clerkUserID string, on bool) error {
	fake.savedClerk = clerkUserID
	fake.savedAnswer = on
	fake.on = on
	return nil
}

func signedIn(request *http.Request) *http.Request {
	ctx := accounts.WithClerkUserID(accounts.WithUserID(request.Context(), uuid.New()), "user_123")
	return request.WithContext(ctx)
}

func serve(store PreferenceStore, request *http.Request) *httptest.ResponseRecorder {
	mux := http.NewServeMux()
	NewPreferencesHandler(store).Routes(mux)
	recorder := httptest.NewRecorder()
	mux.ServeHTTP(recorder, request)
	return recorder
}

func TestPreferencesDefaultToOff(t *testing.T) {
	recorder := serve(&fakePreferenceStore{}, signedIn(httptest.NewRequest("GET", "/api/v1/me/notification-preferences", nil)))
	if recorder.Code != http.StatusOK || !strings.Contains(recorder.Body.String(), `"article_emails":false`) {
		t.Fatalf("%d %s", recorder.Code, recorder.Body.String())
	}
}

func TestPreferencesSaveRecordsTheClerkUser(t *testing.T) {
	store := &fakePreferenceStore{}
	request := signedIn(httptest.NewRequest("PUT", "/api/v1/me/notification-preferences", strings.NewReader(`{"article_emails":true}`)))
	recorder := serve(store, request)
	if recorder.Code != http.StatusOK || !store.savedAnswer || store.savedClerk != "user_123" {
		t.Fatalf("%d saved=%v clerk=%q", recorder.Code, store.savedAnswer, store.savedClerk)
	}
}

func TestPreferencesRejectAMissingAnswer(t *testing.T) {
	request := signedIn(httptest.NewRequest("PUT", "/api/v1/me/notification-preferences", strings.NewReader(`{}`)))
	if recorder := serve(&fakePreferenceStore{}, request); recorder.Code != http.StatusBadRequest {
		t.Fatalf("status %d", recorder.Code)
	}
}

func TestPreferencesRequireSignIn(t *testing.T) {
	request := httptest.NewRequest("GET", "/api/v1/me/notification-preferences", nil)
	if recorder := serve(&fakePreferenceStore{}, request); recorder.Code != http.StatusUnauthorized {
		t.Fatalf("status %d", recorder.Code)
	}
}
