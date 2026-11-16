package articles

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

type fakeLister struct {
	articles []Article
	err      error
}

func (fake *fakeLister) ListPublished(_ context.Context, _ int) ([]Article, error) {
	return fake.articles, fake.err
}

func TestArticlesHandlerReturnsExpectedShape(t *testing.T) {
	published := time.Now().Add(-2 * time.Hour)
	lister := &fakeLister{articles: []Article{{
		ID:             uuid.New(),
		SourceURL:      "https://example.test/source",
		SourceOutlet:   "Example Outlet",
		Topic:          "Policy",
		Headline:       "Headline",
		Dek:            "Dek.",
		Sentiment:      "down",
		SentimentLabel: "New restriction",
		Status:         StatusPublished,
		PublishedAt:    published,
	}}}

	handler := NewHTTPHandler(lister)
	request := httptest.NewRequest(http.MethodGet, "/api/v1/articles", nil)
	response := httptest.NewRecorder()

	handler.Articles(response, request)

	if response.Code != http.StatusOK {
		t.Fatalf("expected status 200, got %d", response.Code)
	}

	var body struct {
		Articles []articleView `json:"articles"`
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if len(body.Articles) != 1 {
		t.Fatalf("expected 1 article, got %d", len(body.Articles))
	}

	article := body.Articles[0]
	if article.TopicLabel != "Policy" || article.Headline != "Headline" {
		t.Fatalf("unexpected article view: %+v", article)
	}
	if article.Author != realTalkByline {
		t.Fatalf("expected byline %q, got %q", realTalkByline, article.Author)
	}
	if article.Outlet != "Example Outlet" {
		t.Fatalf("expected outlet to credit the source, got %q", article.Outlet)
	}
	if article.SourcesHref != "https://example.test/source" {
		t.Fatalf("expected sources_href to link back to the source, got %q", article.SourcesHref)
	}
	if article.Time != "2h" {
		t.Fatalf("expected relative time %q, got %q", "2h", article.Time)
	}
}

func TestArticlesHandlerReturns500OnStoreError(t *testing.T) {
	lister := &fakeLister{err: errors.New("boom")}
	handler := NewHTTPHandler(lister)

	request := httptest.NewRequest(http.MethodGet, "/api/v1/articles", nil)
	response := httptest.NewRecorder()
	handler.Articles(response, request)

	if response.Code != http.StatusInternalServerError {
		t.Fatalf("expected status 500, got %d", response.Code)
	}
}

func TestFormatRelativeTime(t *testing.T) {
	now := time.Date(2026, 11, 11, 12, 0, 0, 0, time.UTC)
	tests := []struct {
		name      string
		published time.Time
		want      string
	}{
		{name: "minutes", published: now.Add(-30 * time.Minute), want: "30m"},
		{name: "under a minute rounds up", published: now.Add(-10 * time.Second), want: "1m"},
		{name: "hours", published: now.Add(-3 * time.Hour), want: "3h"},
		{name: "days", published: now.Add(-50 * time.Hour), want: "2d"},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			if got := formatRelativeTime(test.published, now); got != test.want {
				t.Errorf("formatRelativeTime() = %q, want %q", got, test.want)
			}
		})
	}
}

type fakeReviewer struct {
	listed    []Article
	setID     uuid.UUID
	setStatus Status
	found     bool
	edited    *ArticleEdit
}

func (fake *fakeReviewer) UpdateContent(_ context.Context, id uuid.UUID, edit ArticleEdit, _ EditAuthor) (*Article, error) {
	if !fake.found {
		return nil, nil
	}
	fake.edited = &edit
	return &Article{ID: id, Topic: edit.Topic, Headline: edit.Headline, Dek: edit.Dek, Body: edit.Body,
		Status: StatusPublished, PublishedAt: time.Now()}, nil
}

func (fake *fakeReviewer) ListByStatus(_ context.Context, _ Status, _ int) ([]Article, error) {
	return fake.listed, nil
}

func (fake *fakeReviewer) SetStatus(_ context.Context, id uuid.UUID, status Status) (bool, error) {
	fake.setID, fake.setStatus = id, status
	return fake.found, nil
}

func TestReviewRoutes(t *testing.T) {
	reviewer := uuid.New()
	articleID := uuid.New()

	cases := []struct {
		name       string
		user       uuid.UUID
		method     string
		path       string
		body       string
		found      bool
		wantStatus int
		wantSet    Status
	}{
		{"queue for a reviewer", reviewer, http.MethodGet, "/api/v1/review/articles", "", true, http.StatusOK, ""},
		{"queue for anyone else", uuid.New(), http.MethodGet, "/api/v1/review/articles", "", true, http.StatusForbidden, ""},
		{"queue with a bad status", reviewer, http.MethodGet, "/api/v1/review/articles?status=draft", "", true, http.StatusBadRequest, ""},
		{"publish", reviewer, http.MethodPatch, "/api/v1/review/articles/" + articleID.String(), `{"status":"published"}`, true, http.StatusOK, StatusPublished},
		{"reject", reviewer, http.MethodPatch, "/api/v1/review/articles/" + articleID.String(), `{"status":"rejected"}`, true, http.StatusOK, StatusRejected},
		{"unknown status", reviewer, http.MethodPatch, "/api/v1/review/articles/" + articleID.String(), `{"status":"live"}`, true, http.StatusBadRequest, ""},
		{"extra field", reviewer, http.MethodPatch, "/api/v1/review/articles/" + articleID.String(), `{"status":"published","x":1}`, true, http.StatusBadRequest, ""},
		{"missing article", reviewer, http.MethodPatch, "/api/v1/review/articles/" + articleID.String(), `{"status":"published"}`, false, http.StatusNotFound, StatusPublished},
		{"publish by a non-reviewer", uuid.New(), http.MethodPatch, "/api/v1/review/articles/" + articleID.String(), `{"status":"published"}`, true, http.StatusForbidden, ""},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			fake := &fakeReviewer{found: tc.found}
			handler := NewHTTPHandler(&fakeLister{})
			editors := NewEditors(ReviewConfig{}, nil)
			editors.ids = map[uuid.UUID]bool{reviewer: true}
			handler.EnableReview(fake, editors)
			mux := http.NewServeMux()
			mux.HandleFunc("GET /api/v1/review/articles", handler.ReviewQueue)
			mux.HandleFunc("PATCH /api/v1/review/articles/{id}", handler.Review)

			request := httptest.NewRequest(tc.method, tc.path, strings.NewReader(tc.body))
			request = request.WithContext(accounts.WithUserID(request.Context(), tc.user))
			response := httptest.NewRecorder()
			mux.ServeHTTP(response, request)

			if response.Code != tc.wantStatus {
				t.Fatalf("expected %d, got %d: %s", tc.wantStatus, response.Code, response.Body.String())
			}
			if fake.setStatus != tc.wantSet {
				t.Fatalf("expected status set to %q, got %q", tc.wantSet, fake.setStatus)
			}
		})
	}
}

func TestReviewerIDsMatchAccountIDs(t *testing.T) {
	ids := ReviewerIDs(ReviewConfig{ReviewerClerkIDs: []string{"user_abc"}})
	if !ids[accounts.DeterministicID("user_abc")] || len(ids) != 1 {
		t.Fatalf("unexpected reviewer ids: %v", ids)
	}
}

type fakeDirectory struct {
	emails map[string][]string
	calls  int
	err    error
}

func (fake *fakeDirectory) VerifiedEmails(_ context.Context, clerkUserID string) ([]string, error) {
	fake.calls++
	return fake.emails[clerkUserID], fake.err
}

func signedIn(ctx context.Context, clerkUserID string) context.Context {
	return accounts.WithClerkUserID(accounts.WithUserID(ctx, accounts.DeterministicID(clerkUserID)), clerkUserID)
}

func TestEditorsByVerifiedEmail(t *testing.T) {
	directory := &fakeDirectory{emails: map[string][]string{
		"user_editor": {"other@example.test", "editor@example.test"},
		"user_reader": {"reader@example.test"},
	}}
	editors := NewEditors(ReviewConfig{EditorEmails: []string{" Editor@Example.test "}}, directory)
	ctx := context.Background()

	if !editors.Allowed(signedIn(ctx, "user_editor")) {
		t.Fatal("expected the listed email to be an editor")
	}
	if editors.Allowed(signedIn(ctx, "user_reader")) {
		t.Fatal("expected an unlisted email not to be an editor")
	}
	if editors.Allowed(ctx) {
		t.Fatal("expected a signed-out request not to be an editor")
	}
	calls := directory.calls
	editors.Allowed(signedIn(ctx, "user_editor"))
	if directory.calls != calls {
		t.Fatal("expected the answer to be cached")
	}

	failing := NewEditors(ReviewConfig{EditorEmails: []string{"editor@example.test"}},
		&fakeDirectory{err: errors.New("clerk down")})
	if failing.Allowed(signedIn(ctx, "user_editor")) {
		t.Fatal("expected a failed lookup to deny")
	}
}

func TestEditRoute(t *testing.T) {
	editorID := "user_editor"
	articleID := uuid.New()
	directory := &fakeDirectory{emails: map[string][]string{editorID: {"editor@example.test"}}}

	cases := []struct {
		name       string
		user       string
		body       string
		found      bool
		wantStatus int
	}{
		{"save", editorID, `{"topic":"Rates","headline":"  New   headline ","dek":"Dek.","body":[{"layout":"stack","parts":[{"heading":"Why"},{"text":"Because."},{"text":"  "}]}]}`, true, http.StatusOK},
		{"not an editor", "user_reader", `{"topic":"Rates","headline":"H","dek":"D","body":[]}`, true, http.StatusForbidden},
		{"no headline", editorID, `{"topic":"Rates","headline":" ","dek":"D","body":[]}`, true, http.StatusBadRequest},
		{"no dek", editorID, `{"topic":"Rates","headline":"H","dek":"","body":[]}`, true, http.StatusBadRequest},
		{"unknown topic", editorID, `{"topic":"Gossip","headline":"H","dek":"D","body":[]}`, true, http.StatusBadRequest},
		{"heading and text", editorID, `{"topic":"Rates","headline":"H","dek":"D","body":[{"heading":"a","text":"b"}]}`, true, http.StatusBadRequest},
		{"too long", editorID, `{"topic":"Rates","headline":"H","dek":"D","body":[` + strings.Repeat(`{"text":"`+strings.Repeat("x", 4000)+`"},`, 5) + `{"text":"x"}]}`, true, http.StatusBadRequest},
		{"extra field", editorID, `{"topic":"Rates","headline":"H","dek":"D","body":[],"status":"published"}`, true, http.StatusBadRequest},
		{"missing article", editorID, `{"topic":"Rates","headline":"H","dek":"D","body":[]}`, false, http.StatusNotFound},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			fake := &fakeReviewer{found: tc.found}
			handler := NewHTTPHandler(&fakeLister{})
			handler.EnableReview(fake, NewEditors(ReviewConfig{EditorEmails: []string{"editor@example.test"}}, directory))
			mux := http.NewServeMux()
			mux.HandleFunc("PUT /api/v1/review/articles/{id}/content", handler.Edit)

			request := httptest.NewRequest(http.MethodPut, "/api/v1/review/articles/"+articleID.String()+"/content", strings.NewReader(tc.body))
			request = request.WithContext(signedIn(request.Context(), tc.user))
			response := httptest.NewRecorder()
			mux.ServeHTTP(response, request)

			if response.Code != tc.wantStatus {
				t.Fatalf("expected %d, got %d: %s", tc.wantStatus, response.Code, response.Body.String())
			}
			if tc.wantStatus != http.StatusOK {
				return
			}
			want := ArticleEdit{Topic: "Rates", Headline: "New headline", Dek: "Dek.", Body: []Section{{Layout: LayoutStack, Parts: []Block{{Heading: "Why"}, {Text: "Because."}}}}}
			if fake.edited == nil || fake.edited.Headline != want.Headline || len(fake.edited.Body) != 1 || len(fake.edited.Body[0].Parts) != 2 ||
				fake.edited.Body[0].Parts[0] != want.Body[0].Parts[0] || fake.edited.Body[0].Parts[1] != want.Body[0].Parts[1] {
				t.Fatalf("unexpected saved edit: %+v", fake.edited)
			}
			var out struct {
				Article reviewView `json:"article"`
			}
			if err := json.NewDecoder(response.Body).Decode(&out); err != nil {
				t.Fatal(err)
			}
			if out.Article.Slug != "new-headline-"+articleID.String() {
				t.Fatalf("expected the slug to follow the new headline, got %q", out.Article.Slug)
			}
		})
	}
}
