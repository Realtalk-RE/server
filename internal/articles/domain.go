package articles

import (
	"context"
	"time"

	"github.com/google/uuid"
)

// T Y P E S --------------------------------------- //

// Status is where an article sits in the review pipeline. New articles start
// pending_review; nothing is served to the public feed until a human (or a
// later automated check) promotes it to published.
type Status string

const (
	StatusPendingReview Status = "pending_review"
	StatusPublished     Status = "published"
	// StatusRejected keeps a reviewed-and-declined article out of the review
	// queue without deleting it, so the worker's Exists check still skips
	// its source_url and never pays to rewrite it again.
	StatusRejected Status = "rejected"
)

// ReviewConfig names who may review and edit articles: the Clerk user IDs
// from ARTICLE_REVIEWERS and the email addresses from ARTICLE_EDITOR_EMAILS
// (matched against a signed-in person's verified Clerk emails). Both empty
// means nobody can - the review routes then answer 403 to everyone rather
// than falling open.
type ReviewConfig struct {
	ReviewerClerkIDs []string
	EditorEmails     []string
}

// EmailDirectory looks up a Clerk user's verified email addresses.
// auth.ClerkEmailDirectory satisfies it.
type EmailDirectory interface {
	VerifiedEmails(ctx context.Context, clerkUserID string) ([]string, error)
}

type ArticleEdit struct {
	Topic    string
	Headline string
	Dek      string
	Body     []Section
}

type EditChannel string

const (
	EditedOnSite   EditChannel = "site"
	EditedByClaude EditChannel = "claude"
)

type EditAuthor struct {
	ClerkUserID string
	Via         EditChannel
}

type Revision struct {
	ID        uuid.UUID
	ArticleID uuid.UUID
	Content   ArticleEdit
	EditedBy  string
	EditedVia EditChannel
	SavedAt   time.Time
}

// Topics is the fixed set an article can be classified into - the same five
// labels already live in the web app's topic filter
// (apps/web/src/routes/+page.svelte). No new taxonomy is introduced here.
var Topics = map[string]bool{
	"Local":     true,
	"Market":    true,
	"Policy":    true,
	"Rates":     true,
	"Investing": true,
}

// Article is a rewritten, RealTalk-voiced piece ready for (or already in)
// the public feed. The original scraped text is never persisted - only the
// rewrite's output and the attribution fields needed to credit the source.
type Article struct {
	ID             uuid.UUID
	SourceURL      string
	SourceOutlet   string
	Topic          string
	Headline       string
	Dek            string
	Sentiment      string
	SentimentLabel string
	Body           []Section
	Status         Status
	PublishedAt    time.Time
}

type Section struct {
	Layout string  `json:"layout"`
	Parts  []Block `json:"parts"`
}

const (
	LayoutStack      = "stack"
	LayoutImageLeft  = "image-left"
	LayoutImageRight = "image-right"
	LayoutTextLeft   = "text-left"
	LayoutTextRight  = "text-right"
)

var Layouts = map[string]bool{
	LayoutStack:      true,
	LayoutImageLeft:  true,
	LayoutImageRight: true,
	LayoutTextLeft:   true,
	LayoutTextRight:  true,
}

type Block struct {
	Heading string `json:"heading,omitempty"`
	Text    string `json:"text,omitempty"`
	Image   *Image `json:"image,omitempty"`
}

type Image struct {
	URL     string `json:"url"`
	Alt     string `json:"alt"`
	Caption string `json:"caption,omitempty"`
}

type FeedItem struct {
	SourceURL    string
	SourceOutlet string
	Title        string
	Summary      string
	ImageURL     string
	PublishedAt  time.Time
}

// RewrittenArticle is the structured output of rewriting a FeedItem into
// RealTalk's own voice.
type RewrittenArticle struct {
	Topic          string
	Headline       string
	Dek            string
	Sentiment      string
	SentimentLabel string
	Body           []Block
}

// ArticleStore persists and reads articles.
type ArticleStore interface {
	// Exists reports whether an article for sourceURL has already been
	// ingested, so the (paid, rate-limited) rewrite step is only ever spent
	// on genuinely new items.
	Exists(ctx context.Context, sourceURL string) (bool, error)
	// Insert adds a newly rewritten article. It is a no-op, not an error, if
	// sourceURL was inserted by a concurrent run between the Exists check
	// and this call.
	Insert(ctx context.Context, article Article) error
	// ListPublished returns the most recent published articles, newest
	// first, capped at limit.
	ListPublished(ctx context.Context, limit int) ([]Article, error)
}

// FeedFetcher reads the current entries of a source RSS/Atom feed.
type FeedFetcher interface {
	FetchItems(ctx context.Context, feedURL string) ([]FeedItem, error)
}

// Rewriter turns a scraped FeedItem into RealTalk-voiced copy, classified
// into one of Topics and given a sentiment reading for real-estate
// investors. Implementations must produce a genuine rewrite, not a close
// paraphrase of the source.
type Rewriter interface {
	Rewrite(ctx context.Context, item FeedItem) (RewrittenArticle, error)
}

type EditorialStore interface {
	ListByStatus(ctx context.Context, status Status, limit int) ([]Article, error)
	Get(ctx context.Context, id uuid.UUID) (*Article, error)
	UpdateContent(ctx context.Context, id uuid.UUID, edit ArticleEdit, author EditAuthor) (*Article, error)
	SetStatus(ctx context.Context, id uuid.UUID, status Status) (bool, error)
	ListRevisions(ctx context.Context, articleID uuid.UUID, limit int) ([]Revision, error)
	GetRevision(ctx context.Context, articleID, revisionID uuid.UUID) (*Revision, error)
}
