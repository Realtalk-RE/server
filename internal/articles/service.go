package articles

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"os"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

// Defaults for one ingest run; cmd/articles-worker can override them.
const (
	// DefaultMaxAge drops items older than this — a first run against a
	// week-deep search feed shouldn't rewrite a week of old news.
	DefaultMaxAge = 72 * time.Hour
	// DefaultMaxPerRun caps rewrites (paid model calls) in one run. Newest
	// items go first; anything left over is picked up by the next run.
	DefaultMaxPerRun = 30
	// maxFailuresInARow stops a run when rewrites keep failing (a bad key, an
	// outage) instead of spending a request on every remaining item.
	maxFailuresInARow = 3
)

// ArticleService owns the ingest pipeline:
//
//	sources → fetch → clean links → drop junk / off-topic / old → drop
//	the same story from a second outlet → rewrite → store as pending_review
//
// Reading published articles back out doesn't need this service - the HTTP
// layer reads directly from ArticleStore - so this type is only ever
// constructed by cmd/articles-worker, not the long-running api process.
type ArticleService struct {
	fetchers  map[string]FeedFetcher
	rewriter  Rewriter
	store     ArticleStore
	newID     func() uuid.UUID
	now       func() time.Time
	MaxAge    time.Duration
	MaxPerRun int
}

// NewArticleService returns an ingest service that reads RSS/Atom sources
// with fetcher. Add other source kinds with AddFetcher.
func NewArticleService(fetcher FeedFetcher, rewriter Rewriter, store ArticleStore) *ArticleService {
	return &ArticleService{
		fetchers:  map[string]FeedFetcher{SourceKindFeed: fetcher},
		rewriter:  rewriter,
		store:     store,
		newID:     uuid.New,
		now:       time.Now,
		MaxAge:    DefaultMaxAge,
		MaxPerRun: DefaultMaxPerRun,
	}
}

// AddFetcher registers the fetcher for a source kind (e.g. SourceKindXList).
func (service *ArticleService) AddFetcher(kind string, fetcher FeedFetcher) {
	service.fetchers[kind] = fetcher
}

// IngestStats counts what one run did, for the worker's log line.
type IngestStats struct {
	Fetched, Blocked, OffTopic, TooOld, Duplicate, AlreadySeen, Rewritten, Failed int
	// Ungrounded counts rewrites dropped for stating a number the source
	// doesn't (see Ground). They don't count toward stopping the run: the
	// model is working, it just overreached on that item.
	Ungrounded int
}

// Ingest runs every source through the pipeline. One source or item failing
// is logged and skipped rather than aborting the run - a single broken
// source must not block every other source from being ingested.
func (service *ArticleService) Ingest(ctx context.Context, sources []Source) IngestStats {
	var stats IngestStats
	var candidates []FeedItem
	for _, source := range sources {
		fetcher, ok := service.fetchers[source.Kind]
		if !ok {
			slog.Warn("No fetcher for source; skipping", "source", source.Name, "kind", source.Kind)
			continue
		}
		items, err := fetcher.FetchItems(ctx, source.URL)
		if err != nil {
			slog.Error("Fetch source", "source", source.Name, "error", err)
			continue
		}
		stats.Fetched += len(items)
		candidates = append(candidates, service.keep(source, items, &stats)...)
	}

	// Newest first, so the per-run cap and the duplicate check both favor the
	// freshest report of a story.
	sort.SliceStable(candidates, func(i, j int) bool {
		return candidates[i].PublishedAt.After(candidates[j].PublishedAt)
	})

	var seenURLs = map[string]bool{}
	var seenTitles []map[string]bool
	failuresInARow := 0
	for _, item := range candidates {
		if failuresInARow >= maxFailuresInARow {
			slog.Error("Stopping run: rewrites keep failing", "failures_in_a_row", failuresInARow)
			break
		}
		if service.MaxPerRun > 0 && stats.Rewritten >= service.MaxPerRun {
			break
		}
		if seenURLs[item.SourceURL] {
			stats.Duplicate++
			continue
		}
		seenURLs[item.SourceURL] = true
		words := titleWords(item.Title)
		if repeatsStory(words, seenTitles) {
			stats.Duplicate++
			continue
		}
		seenTitles = append(seenTitles, words)

		switch service.ingestItem(ctx, item) {
		case outcomeExists:
			stats.AlreadySeen++
		case outcomeRewritten:
			stats.Rewritten++
			failuresInARow = 0
		case outcomeFailed:
			stats.Failed++
			failuresInARow++
		case outcomeUngrounded:
			stats.Ungrounded++
			failuresInARow = 0
		}
	}
	return stats
}

// keep applies the per-item rules: clean the link, then drop ads/gossip, old
// items, and (for broad sources) anything that isn't about real estate.
func (service *ArticleService) keep(source Source, items []FeedItem, stats *IngestStats) []FeedItem {
	cutoff := service.now().Add(-service.MaxAge)
	kept := make([]FeedItem, 0, len(items))
	for _, item := range items {
		item.SourceURL = CanonicalURL(item.SourceURL)
		switch {
		case isBlocked(item):
			stats.Blocked++
		case service.MaxAge > 0 && !item.PublishedAt.IsZero() && item.PublishedAt.Before(cutoff):
			stats.TooOld++
		case source.Broad && !mentionsRealEstate(item):
			stats.OffTopic++
		default:
			kept = append(kept, item)
		}
	}
	return kept
}

func repeatsStory(words map[string]bool, seen []map[string]bool) bool {
	for _, earlier := range seen {
		if sameStory(words, earlier) {
			return true
		}
	}
	return false
}

type ingestOutcome int

const (
	outcomeFailed ingestOutcome = iota
	outcomeExists
	outcomeRewritten
	outcomeUngrounded
)

func (service *ArticleService) ingestItem(ctx context.Context, item FeedItem) ingestOutcome {
	exists, err := service.store.Exists(ctx, item.SourceURL)
	if err != nil {
		slog.Error("Check article exists", "source_url", item.SourceURL, "error", err)
		return outcomeFailed
	}
	if exists {
		return outcomeExists
	}

	rewritten, err := service.rewriter.Rewrite(ctx, item)
	if err != nil {
		slog.Error("Rewrite article", "source_url", item.SourceURL, "error", err)
		return outcomeFailed
	}
	rewritten, err = Ground(item, rewritten)
	if err != nil {
		slog.Warn("Dropping rewrite", "source_url", item.SourceURL, "reason", err)
		return outcomeUngrounded
	}

	publishedAt := item.PublishedAt
	if publishedAt.IsZero() {
		publishedAt = service.now().UTC()
	}
	article := Article{
		ID:             service.newID(),
		SourceURL:      item.SourceURL,
		SourceOutlet:   item.SourceOutlet,
		Topic:          rewritten.Topic,
		Headline:       rewritten.Headline,
		Dek:            rewritten.Dek,
		Sentiment:      rewritten.Sentiment,
		SentimentLabel: rewritten.SentimentLabel,
		Body:           WithCitation(rewritten.Body, item),
		Status:         StatusPendingReview,
		PublishedAt:    publishedAt,
	}
	if err := service.store.Insert(ctx, article); err != nil {
		slog.Error("Insert article", "source_url", item.SourceURL, "error", err)
		return outcomeFailed
	}
	return outcomeRewritten
}

// ReviewConfigFromEnv reads ARTICLE_REVIEWERS (comma-separated Clerk user
// IDs) and ARTICLE_EDITOR_EMAILS (comma-separated email addresses). Both are
// optional: unset, the review and edit routes deny everyone.
func ReviewConfigFromEnv() ReviewConfig {
	return ReviewConfig{
		ReviewerClerkIDs: splitList(os.Getenv("ARTICLE_REVIEWERS")),
		EditorEmails:     splitList(strings.ToLower(os.Getenv("ARTICLE_EDITOR_EMAILS"))),
	}
}

func splitList(value string) []string {
	var out []string
	for _, part := range strings.Split(value, ",") {
		if part = strings.TrimSpace(part); part != "" {
			out = append(out, part)
		}
	}
	return out
}

// ReviewerIDs maps the configured Clerk user IDs to the internal account IDs
// requests carry, the same way auth provisions accounts.
func ReviewerIDs(config ReviewConfig) map[uuid.UUID]bool {
	ids := make(map[uuid.UUID]bool, len(config.ReviewerClerkIDs))
	for _, clerkUserID := range config.ReviewerClerkIDs {
		ids[accounts.DeterministicID(clerkUserID)] = true
	}
	return ids
}

// editorCacheTTL is how long one person's editor answer is kept before
// Clerk is asked again, so reading the site doesn't cost a Clerk call per
// page. Removing someone from ARTICLE_EDITOR_EMAILS needs a restart anyway.
const editorCacheTTL = 10 * time.Minute

// Editors answers "may this signed-in person review and edit articles?":
// yes when their account is in ARTICLE_REVIEWERS, or one of their verified
// Clerk emails is in ARTICLE_EDITOR_EMAILS.
type Editors struct {
	ids       map[uuid.UUID]bool
	emails    map[string]bool
	directory EmailDirectory // nil: emails are never checked
	now       func() time.Time

	mu    sync.Mutex
	cache map[string]editorAnswer
}

type editorAnswer struct {
	allowed bool
	expires time.Time
}

// NewEditors builds the editor check from config. directory may be nil when
// no emails are configured.
func NewEditors(config ReviewConfig, directory EmailDirectory) *Editors {
	emails := make(map[string]bool, len(config.EditorEmails))
	for _, email := range config.EditorEmails {
		emails[strings.ToLower(strings.TrimSpace(email))] = true
	}
	return &Editors{
		ids:       ReviewerIDs(config),
		emails:    emails,
		directory: directory,
		now:       time.Now,
		cache:     map[string]editorAnswer{},
	}
}

// Allowed reports whether the request's person is an editor. A failed Clerk
// lookup answers false (and isn't cached), never true.
func (editors *Editors) Allowed(ctx context.Context) bool {
	if editors == nil {
		return false
	}
	accountID, ok := accounts.UserID(ctx)
	if !ok {
		return false
	}
	if editors.ids[accountID] {
		return true
	}
	clerkUserID, ok := accounts.ClerkUserID(ctx)
	if !ok || len(editors.emails) == 0 || editors.directory == nil {
		return false
	}

	now := editors.now()
	editors.mu.Lock()
	answer, cached := editors.cache[clerkUserID]
	editors.mu.Unlock()
	if cached && now.Before(answer.expires) {
		return answer.allowed
	}

	emails, err := editors.directory.VerifiedEmails(ctx, clerkUserID)
	if err != nil {
		slog.Error("Look up editor emails", "error", err)
		return false
	}
	allowed := false
	for _, email := range emails {
		if editors.emails[strings.ToLower(email)] {
			allowed = true
			break
		}
	}
	editors.mu.Lock()
	editors.cache[clerkUserID] = editorAnswer{allowed: allowed, expires: now.Add(editorCacheTTL)}
	editors.mu.Unlock()
	return allowed
}

// Limits on an edit, so one request can't store a book.
const (
	maxHeadlineRunes = 200
	maxDekRunes      = 600
	maxBlockRunes    = 5000
	maxEditBlocks    = 200
	// maxBodyColumnChars is the body column's CHECK (migration 00008).
	maxBodyColumnChars = 20000
)

// ErrInvalidEdit is returned for an edit that can't be saved; its message
// says why, in words the editor can act on.
type ErrInvalidEdit struct{ Reason string }

func (err ErrInvalidEdit) Error() string { return err.Reason }

// CleanEdit trims an edit and checks it: a headline is required, the topic
// is one of Topics, each block is a heading or a paragraph (never both),
// and empty blocks are dropped.
func CleanEdit(edit ArticleEdit) (ArticleEdit, error) {
	clean := ArticleEdit{
		Topic:    strings.TrimSpace(edit.Topic),
		Headline: strings.Join(strings.Fields(edit.Headline), " "),
		Dek:      strings.TrimSpace(edit.Dek),
	}
	if clean.Headline == "" {
		return ArticleEdit{}, ErrInvalidEdit{"Add a headline."}
	}
	if utf8.RuneCountInString(clean.Headline) > maxHeadlineRunes {
		return ArticleEdit{}, ErrInvalidEdit{fmt.Sprintf("Keep the headline under %d characters.", maxHeadlineRunes)}
	}
	if clean.Dek == "" {
		return ArticleEdit{}, ErrInvalidEdit{"Add a summary under the headline."}
	}
	if utf8.RuneCountInString(clean.Dek) > maxDekRunes {
		return ArticleEdit{}, ErrInvalidEdit{fmt.Sprintf("Keep the summary under %d characters.", maxDekRunes)}
	}
	if !Topics[clean.Topic] {
		return ArticleEdit{}, ErrInvalidEdit{"Pick a topic."}
	}
	for _, block := range edit.Body {
		heading, text := strings.TrimSpace(block.Heading), strings.TrimSpace(block.Text)
		if heading != "" && text != "" {
			return ArticleEdit{}, ErrInvalidEdit{"A block is a heading or a paragraph, not both."}
		}
		if heading == "" && text == "" {
			continue
		}
		if utf8.RuneCountInString(heading)+utf8.RuneCountInString(text) > maxBlockRunes {
			return ArticleEdit{}, ErrInvalidEdit{fmt.Sprintf("Keep each paragraph under %d characters.", maxBlockRunes)}
		}
		clean.Body = append(clean.Body, Block{Heading: heading, Text: text})
	}
	if len(clean.Body) > maxEditBlocks {
		return ArticleEdit{}, ErrInvalidEdit{fmt.Sprintf("Keep the story under %d paragraphs.", maxEditBlocks)}
	}
	// The body column holds at most 20,000 characters of JSON (migration
	// 00008); Postgres prints a space after each colon and comma, so allow
	// for those on top of Go's encoding.
	if encoded := encodeBody(clean.Body); utf8.RuneCount(encoded)+3*len(clean.Body) > maxBodyColumnChars {
		return ArticleEdit{}, ErrInvalidEdit{"This story is too long to save. Cut it down a little."}
	}
	return clean, nil
}

// ErrInvalidStatus is returned for a review status outside the closed set.
var ErrInvalidStatus = errors.New("invalid article status")

// ParseStatus turns a status from a request into a Status, or
// ErrInvalidStatus.
func ParseStatus(value string) (Status, error) {
	switch status := Status(value); status {
	case StatusPendingReview, StatusPublished, StatusRejected:
		return status, nil
	default:
		return "", ErrInvalidStatus
	}
}

var (
	ErrArticleNotFound  = errors.New("article not found")
	ErrRevisionNotFound = errors.New("revision not found")
)

const (
	DefaultEditorialListLimit = 30
	MaxEditorialListLimit     = 100
	DefaultRevisionListLimit  = 20
	MaxRevisionListLimit      = 50
)

type EditorialService struct {
	store EditorialStore
}

func NewEditorialService(store EditorialStore) *EditorialService {
	return &EditorialService{store: store}
}

func clampLimit(requested, fallback, ceiling int) int {
	if requested <= 0 {
		return fallback
	}
	return min(requested, ceiling)
}

func (service *EditorialService) List(ctx context.Context, status Status, limit int) ([]Article, error) {
	return service.store.ListByStatus(ctx, status, clampLimit(limit, DefaultEditorialListLimit, MaxEditorialListLimit))
}

func (service *EditorialService) Get(ctx context.Context, id uuid.UUID) (Article, error) {
	article, err := service.store.Get(ctx, id)
	if err != nil {
		return Article{}, err
	}
	if article == nil {
		return Article{}, ErrArticleNotFound
	}
	return *article, nil
}

func (service *EditorialService) Edit(ctx context.Context, id uuid.UUID, edit ArticleEdit, author EditAuthor) (Article, error) {
	clean, err := CleanEdit(edit)
	if err != nil {
		return Article{}, err
	}
	saved, err := service.store.UpdateContent(ctx, id, clean, author)
	if err != nil {
		return Article{}, err
	}
	if saved == nil {
		return Article{}, ErrArticleNotFound
	}
	return *saved, nil
}

func (service *EditorialService) SetStatus(ctx context.Context, id uuid.UUID, status Status) error {
	if _, err := ParseStatus(string(status)); err != nil {
		return err
	}
	found, err := service.store.SetStatus(ctx, id, status)
	if err != nil {
		return err
	}
	if !found {
		return ErrArticleNotFound
	}
	return nil
}

func (service *EditorialService) Revisions(ctx context.Context, articleID uuid.UUID, limit int) ([]Revision, error) {
	return service.store.ListRevisions(ctx, articleID, clampLimit(limit, DefaultRevisionListLimit, MaxRevisionListLimit))
}

func (service *EditorialService) Restore(ctx context.Context, articleID, revisionID uuid.UUID, author EditAuthor) (Article, error) {
	revision, err := service.store.GetRevision(ctx, articleID, revisionID)
	if err != nil {
		return Article{}, err
	}
	if revision == nil {
		return Article{}, ErrRevisionNotFound
	}
	return service.Edit(ctx, articleID, revision.Content, author)
}
