package articles

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/google/uuid"
)

// storeFake lists and gets; only published articles are in it.
type storeFake struct{ published map[uuid.UUID]Article }

func (fake storeFake) ListPublished(context.Context, int) ([]Article, error) { return nil, nil }

func (fake storeFake) GetPublished(_ context.Context, id uuid.UUID) (*Article, error) {
	if article, ok := fake.published[id]; ok {
		return &article, nil
	}
	return nil, nil
}

func TestSlugIsHeadlineWordsThenID(t *testing.T) {
	id := uuid.MustParse("4f2a9c1e-0000-4000-8000-000000000001")
	got := Slug(Article{ID: id, Headline: "Phoenix rents rise — for a 4th month as listings pile up, again!"})
	want := "phoenix-rents-rise-for-a-4th-month-as-" + id.String()
	if got != want {
		t.Fatalf("Slug = %q, want %q", got, want)
	}
	if got := Slug(Article{ID: id, Headline: "—"}); got != id.String() {
		t.Fatalf("punctuation-only headline slug = %q, want the bare id", got)
	}
}

func TestIDFromSlug(t *testing.T) {
	id := uuid.New()
	for _, slug := range []string{id.String(), "any-words-" + id.String()} {
		if got, ok := IDFromSlug(slug); !ok || got != id {
			t.Fatalf("IDFromSlug(%q) = %v, %v", slug, got, ok)
		}
	}
	for _, slug := range []string{"", "nope", "words" + id.String(), "words-not-a-uuid-at-all-0000000000000"} {
		if _, ok := IDFromSlug(slug); ok {
			t.Fatalf("IDFromSlug(%q) should fail", slug)
		}
	}
}

func serveArticle(handler *HTTPHandler, slug string) *httptest.ResponseRecorder {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/v1/articles/{slug}", handler.Article)
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/api/v1/articles/"+slug, nil))
	return rec
}

func TestArticleReturnsPublishedBySlug(t *testing.T) {
	article := Article{ID: uuid.New(), Headline: "Rates fall", Dek: "Dek", Topic: "Rates", SourceOutlet: "Outlet", SourceURL: "https://example.com/a", PublishedAt: time.Now()}
	handler := NewHTTPHandler(storeFake{published: map[uuid.UUID]Article{article.ID: article}})

	rec := serveArticle(handler, "rates-fall-"+article.ID.String())
	if rec.Code != http.StatusOK {
		t.Fatalf("got %d, want 200", rec.Code)
	}
	var body struct {
		Article articleView `json:"article"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if body.Article.ID != article.ID.String() || body.Article.Slug != "rates-fall-"+article.ID.String() {
		t.Fatalf("article = %+v", body.Article)
	}
}

func TestArticleUnknownOrUnpublishedIs404(t *testing.T) {
	handler := NewHTTPHandler(storeFake{published: map[uuid.UUID]Article{}})
	for _, slug := range []string{"not-a-slug", uuid.New().String()} {
		if rec := serveArticle(handler, slug); rec.Code != http.StatusNotFound {
			t.Fatalf("%q: got %d, want 404", slug, rec.Code)
		}
	}
}
