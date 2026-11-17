package articles

import (
	"context"
	"errors"
	"testing"

	"github.com/google/uuid"
)

type fakeFetcher struct {
	itemsByFeed map[string][]FeedItem
	errByFeed   map[string]error
}

func (fake *fakeFetcher) FetchItems(_ context.Context, feedURL string) ([]FeedItem, error) {
	if err := fake.errByFeed[feedURL]; err != nil {
		return nil, err
	}
	return fake.itemsByFeed[feedURL], nil
}

type fakeRewriter struct {
	errBySourceURL map[string]error
}

func (fake *fakeRewriter) Rewrite(_ context.Context, item FeedItem) (RewrittenArticle, error) {
	if err := fake.errBySourceURL[item.SourceURL]; err != nil {
		return RewrittenArticle{}, err
	}
	return RewrittenArticle{
		Topic:          "Investing",
		Headline:       "Rewritten: " + item.Title,
		Dek:            "Rewritten dek.",
		Sentiment:      "up",
		SentimentLabel: "Good news",
	}, nil
}

type fakeStore struct {
	existing  map[string]bool
	inserted  []Article
	existsErr error
	insertErr error
}

func (fake *fakeStore) Exists(_ context.Context, sourceURL string) (bool, error) {
	if fake.existsErr != nil {
		return false, fake.existsErr
	}
	return fake.existing[sourceURL], nil
}

func (fake *fakeStore) Insert(_ context.Context, article Article) error {
	if fake.insertErr != nil {
		return fake.insertErr
	}
	fake.inserted = append(fake.inserted, article)
	return nil
}

func (fake *fakeStore) ListPublished(_ context.Context, _ int) ([]Article, error) {
	return nil, nil
}

func TestIngestSkipsExistingItems(t *testing.T) {
	fetcher := &fakeFetcher{itemsByFeed: map[string][]FeedItem{
		"https://feed.test/a": {{SourceURL: "https://example.test/already-seen", Title: "Old"}},
	}}
	store := &fakeStore{existing: map[string]bool{"https://example.test/already-seen": true}}

	service := NewArticleService(fetcher, &fakeRewriter{}, store)
	service.Ingest(context.Background(), FeedSources("https://feed.test/a"))

	if len(store.inserted) != 0 {
		t.Fatalf("expected no inserts for an already-seen item, got %d", len(store.inserted))
	}
}

func TestIngestPublishesNewItemsWithoutReview(t *testing.T) {
	fetcher := &fakeFetcher{itemsByFeed: map[string][]FeedItem{
		"https://feed.test/a": {{SourceURL: "https://example.test/new", Title: "New item about Phoenix rents", SourceOutlet: "Example"}},
	}}
	store := &fakeStore{existing: map[string]bool{}}

	service := NewArticleService(fetcher, &fakeRewriter{}, store)
	service.Ingest(context.Background(), FeedSources("https://feed.test/a"))

	if len(store.inserted) != 1 {
		t.Fatalf("expected 1 insert, got %d", len(store.inserted))
	}
	article := store.inserted[0]
	if article.Status != StatusPublished {
		t.Fatalf("expected status %q, got %q", StatusPublished, article.Status)
	}
	if article.SourceURL != "https://example.test/new" {
		t.Fatalf("unexpected source url: %q", article.SourceURL)
	}
	if article.Headline != "Rewritten: New item about Phoenix rents" {
		t.Fatalf("expected rewritten headline, got %q", article.Headline)
	}
}

func TestIngestNamesTheOutletFromTheSourceWhenSet(t *testing.T) {
	fetcher := &fakeFetcher{itemsByFeed: map[string][]FeedItem{
		"https://feed.test/a": {{SourceURL: "https://example.test/new", Title: "New item about Phoenix rents", SourceOutlet: "News | Real Estate News & Insights | example.com"}},
	}}
	store := &fakeStore{existing: map[string]bool{}}

	service := NewArticleService(fetcher, &fakeRewriter{}, store)
	service.Ingest(context.Background(), []Source{{Name: "Example", Kind: SourceKindFeed, URL: "https://feed.test/a", Outlet: "Example.com"}})

	if len(store.inserted) != 1 {
		t.Fatalf("expected 1 insert, got %d", len(store.inserted))
	}
	if got := store.inserted[0].SourceOutlet; got != "Example.com" {
		t.Fatalf("expected the source's outlet name, got %q", got)
	}
}

func TestIngestContinuesPastOneBadFeed(t *testing.T) {
	fetcher := &fakeFetcher{
		itemsByFeed: map[string][]FeedItem{
			"https://feed.test/good": {{SourceURL: "https://example.test/ok", Title: "Ok item from the good feed"}},
		},
		errByFeed: map[string]error{
			"https://feed.test/bad": errors.New("boom"),
		},
	}
	store := &fakeStore{existing: map[string]bool{}}

	service := NewArticleService(fetcher, &fakeRewriter{}, store)
	service.Ingest(context.Background(), FeedSources("https://feed.test/bad", "https://feed.test/good"))

	if len(store.inserted) != 1 {
		t.Fatalf("expected the good feed to still be ingested, got %d inserts", len(store.inserted))
	}
}

func TestIngestSkipsItemsThatFailToRewrite(t *testing.T) {
	fetcher := &fakeFetcher{itemsByFeed: map[string][]FeedItem{
		"https://feed.test/a": {{SourceURL: "https://example.test/unrewritable", Title: "Bad"}},
	}}
	store := &fakeStore{existing: map[string]bool{}}
	rewriter := &fakeRewriter{errBySourceURL: map[string]error{"https://example.test/unrewritable": errors.New("rewrite failed")}}

	service := NewArticleService(fetcher, rewriter, store)
	service.Ingest(context.Background(), FeedSources("https://feed.test/a"))

	if len(store.inserted) != 0 {
		t.Fatalf("expected no insert when rewriting fails, got %d", len(store.inserted))
	}
}

type fakeEditorialStore struct {
	articles  map[uuid.UUID]Article
	revisions map[uuid.UUID]Revision
	saved     []ArticleEdit
	authors   []EditAuthor
	statuses  map[uuid.UUID]Status
	listLimit int
	revLimit  int
}

func (fake *fakeEditorialStore) ListByStatus(_ context.Context, _ Status, limit int) ([]Article, error) {
	fake.listLimit = limit
	return nil, nil
}

func (fake *fakeEditorialStore) Get(_ context.Context, id uuid.UUID) (*Article, error) {
	article, ok := fake.articles[id]
	if !ok {
		return nil, nil
	}
	return &article, nil
}

func (fake *fakeEditorialStore) UpdateContent(_ context.Context, id uuid.UUID, edit ArticleEdit, author EditAuthor) (*Article, error) {
	article, ok := fake.articles[id]
	if !ok {
		return nil, nil
	}
	fake.saved = append(fake.saved, edit)
	fake.authors = append(fake.authors, author)
	article.Topic, article.Headline, article.Dek, article.Body = edit.Topic, edit.Headline, edit.Dek, edit.Body
	fake.articles[id] = article
	return &article, nil
}

func (fake *fakeEditorialStore) SetStatus(_ context.Context, id uuid.UUID, status Status) (bool, error) {
	if _, ok := fake.articles[id]; !ok {
		return false, nil
	}
	fake.statuses[id] = status
	return true, nil
}

func (fake *fakeEditorialStore) ListRevisions(_ context.Context, _ uuid.UUID, limit int) ([]Revision, error) {
	fake.revLimit = limit
	return nil, nil
}

func (fake *fakeEditorialStore) GetRevision(_ context.Context, articleID, revisionID uuid.UUID) (*Revision, error) {
	revision, ok := fake.revisions[revisionID]
	if !ok || revision.ArticleID != articleID {
		return nil, nil
	}
	return &revision, nil
}

func newFakeEditorialStore(article Article) *fakeEditorialStore {
	return &fakeEditorialStore{
		articles:  map[uuid.UUID]Article{article.ID: article},
		revisions: map[uuid.UUID]Revision{},
		statuses:  map[uuid.UUID]Status{},
	}
}

func TestEditorialEditCleansBeforeSaving(t *testing.T) {
	article := Article{ID: uuid.New(), Topic: "Local", Headline: "Old", Dek: "Old dek", Status: StatusPublished}
	store := newFakeEditorialStore(article)
	service := NewEditorialService(store)
	author := EditAuthor{ClerkUserID: "user_1", Via: EditedByClaude}

	saved, err := service.Edit(context.Background(), article.ID, ArticleEdit{Topic: "Rates", Headline: "  New   headline ", Dek: " A dek "}, author)
	if err != nil {
		t.Fatal(err)
	}
	if saved.Headline != "New headline" || saved.Dek != "A dek" || saved.Topic != "Rates" {
		t.Fatalf("saved = %+v", saved)
	}
	if store.authors[0] != author {
		t.Fatalf("author = %+v", store.authors[0])
	}

	if _, err := service.Edit(context.Background(), article.ID, ArticleEdit{Topic: "Rates", Headline: "x"}, author); !errors.As(err, new(ErrInvalidEdit)) {
		t.Fatalf("missing dek: err = %v, want ErrInvalidEdit", err)
	}
	if len(store.saved) != 1 {
		t.Fatalf("an invalid edit reached the store")
	}
	if _, err := service.Edit(context.Background(), uuid.New(), ArticleEdit{Topic: "Rates", Headline: "x", Dek: "y"}, author); !errors.Is(err, ErrArticleNotFound) {
		t.Fatalf("unknown article: err = %v", err)
	}
}

func TestEditorialRestorePutsTheRevisionBack(t *testing.T) {
	article := Article{ID: uuid.New(), Topic: "Local", Headline: "Current", Dek: "Current dek"}
	store := newFakeEditorialStore(article)
	earlier := Revision{ID: uuid.New(), ArticleID: article.ID, Content: ArticleEdit{Topic: "Market", Headline: "Earlier", Dek: "Earlier dek", Body: []Section{{Layout: LayoutStack, Parts: []Block{{Text: "Para"}}}}}}
	other := Revision{ID: uuid.New(), ArticleID: uuid.New(), Content: earlier.Content}
	store.revisions[earlier.ID] = earlier
	store.revisions[other.ID] = other
	service := NewEditorialService(store)
	author := EditAuthor{ClerkUserID: "user_1", Via: EditedByClaude}

	restored, err := service.Restore(context.Background(), article.ID, earlier.ID, author)
	if err != nil {
		t.Fatal(err)
	}
	if restored.Headline != "Earlier" || restored.Topic != "Market" || len(restored.Body) != 1 {
		t.Fatalf("restored = %+v", restored)
	}
	if _, err := service.Restore(context.Background(), article.ID, other.ID, author); !errors.Is(err, ErrRevisionNotFound) {
		t.Fatalf("another article's revision: err = %v, want ErrRevisionNotFound", err)
	}
}

func TestEditorialStatusAndLimits(t *testing.T) {
	article := Article{ID: uuid.New()}
	store := newFakeEditorialStore(article)
	service := NewEditorialService(store)

	if err := service.SetStatus(context.Background(), article.ID, Status("live")); !errors.Is(err, ErrInvalidStatus) {
		t.Fatalf("bad status: err = %v", err)
	}
	if err := service.SetStatus(context.Background(), uuid.New(), StatusPublished); !errors.Is(err, ErrArticleNotFound) {
		t.Fatalf("unknown article: err = %v", err)
	}
	if err := service.SetStatus(context.Background(), article.ID, StatusRejected); err != nil || store.statuses[article.ID] != StatusRejected {
		t.Fatalf("reject: err = %v status = %s", err, store.statuses[article.ID])
	}

	limits := []struct{ requested, wantList, wantRevisions int }{
		{0, DefaultEditorialListLimit, DefaultRevisionListLimit},
		{-5, DefaultEditorialListLimit, DefaultRevisionListLimit},
		{7, 7, 7},
		{10000, MaxEditorialListLimit, MaxRevisionListLimit},
	}
	for _, limit := range limits {
		_, _ = service.List(context.Background(), StatusPublished, limit.requested)
		_, _ = service.Revisions(context.Background(), article.ID, limit.requested)
		if store.listLimit != limit.wantList || store.revLimit != limit.wantRevisions {
			t.Fatalf("limit %d: list %d revisions %d", limit.requested, store.listLimit, store.revLimit)
		}
	}
}
