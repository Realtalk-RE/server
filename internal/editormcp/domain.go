package editormcp

import (
	"context"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
	"github.com/BetterGuests/BetterGuests-Server/internal/auth"
)

type Config struct {
	ResourceURL         string
	AuthorizationServer string
	SiteURL             string
}

type Editorial interface {
	List(ctx context.Context, status articles.Status, limit int) ([]articles.Article, error)
	Get(ctx context.Context, id uuid.UUID) (articles.Article, error)
	Edit(ctx context.Context, id uuid.UUID, edit articles.ArticleEdit, author articles.EditAuthor) (articles.Article, error)
	SetStatus(ctx context.Context, id uuid.UUID, status articles.Status) error
	Revisions(ctx context.Context, articleID uuid.UUID, limit int) ([]articles.Revision, error)
	Restore(ctx context.Context, articleID, revisionID uuid.UUID, author articles.EditAuthor) (articles.Article, error)
}

type EditorCheck interface {
	Allowed(ctx context.Context) bool
}

type AccessTokenVerifier interface {
	VerifyAccessToken(ctx context.Context, accessToken string) (auth.OAuthIdentity, error)
}

type BodyImage struct {
	URL     string `json:"url" jsonschema:"an https link to a public picture (JPEG, PNG or WebP, 10 MB at most); the server copies a new picture into its own storage when the article is saved; pictures already in the story are left as they are"`
	Alt     string `json:"alt" jsonschema:"what the picture shows, for screen readers; required"`
	Caption string `json:"caption,omitempty" jsonschema:"optional line shown under the picture"`
}

type BodyPart struct {
	Heading string     `json:"heading,omitempty" jsonschema:"a section head; use only in a stack section"`
	Text    string     `json:"text,omitempty" jsonschema:"a paragraph"`
	Image   *BodyImage `json:"image,omitempty" jsonschema:"a picture; a part is a heading, a paragraph or a picture"`
}

type BodySection struct {
	Layout string     `json:"layout" jsonschema:"stack (parts in order), image-left, image-right (one picture beside one paragraph), text-left or text-right (two paragraphs side by side)"`
	Parts  []BodyPart `json:"parts"`
}

type ArticleView struct {
	ID             string        `json:"id"`
	Slug           string        `json:"slug"`
	URL            string        `json:"url,omitempty"`
	Status         string        `json:"status"`
	Topic          string        `json:"topic"`
	Headline       string        `json:"headline"`
	Dek            string        `json:"dek"`
	Body           []BodySection `json:"body"`
	SourceURL      string        `json:"source_url"`
	SourceOutlet   string        `json:"source_outlet"`
	SentimentLabel string        `json:"sentiment_label,omitempty"`
	PublishedAt    string        `json:"published_at"`
}

type ArticleSummary struct {
	ID          string `json:"id"`
	Slug        string `json:"slug"`
	URL         string `json:"url,omitempty"`
	Status      string `json:"status"`
	Topic       string `json:"topic"`
	Headline    string `json:"headline"`
	PublishedAt string `json:"published_at"`
}

type RevisionView struct {
	ID        string `json:"id"`
	Headline  string `json:"headline"`
	EditedVia string `json:"edited_via"`
	EditedBy  string `json:"edited_by"`
	SavedAt   string `json:"saved_at"`
}

type WhoAmIInput struct{}

type WhoAmIOutput struct {
	ClerkUserID string `json:"clerk_user_id"`
	Editor      bool   `json:"editor"`
}

type WritingGuideInput struct{}

type WritingGuideOutput struct {
	Guide  string   `json:"guide"`
	Topics []string `json:"topics"`
}

type ListArticlesInput struct {
	Status string `json:"status,omitempty" jsonschema:"published (default), pending_review or rejected"`
	Limit  int    `json:"limit,omitempty" jsonschema:"how many to return, newest first; default 30, at most 100"`
}

type ListArticlesOutput struct {
	Articles []ArticleSummary `json:"articles"`
}

type ArticleRef struct {
	Article string `json:"article" jsonschema:"the article's id, its slug, or its link on the site"`
}

type ArticleOutput struct {
	Article ArticleView `json:"article"`
	Note    string      `json:"note,omitempty"`
}

type UpdateArticleInput struct {
	Article  string         `json:"article" jsonschema:"the article's id, its slug, or its link on the site"`
	Topic    *string        `json:"topic,omitempty" jsonschema:"one of Local, Market, Policy, Rates, Investing; leave out to keep it"`
	Headline *string        `json:"headline,omitempty" jsonschema:"leave out to keep the current headline"`
	Dek      *string        `json:"dek,omitempty" jsonschema:"the summary under the headline; leave out to keep it"`
	Body     *[]BodySection `json:"body,omitempty" jsonschema:"the whole story, in order; it replaces the current body; leave out to keep it"`
}

type SetStatusInput struct {
	Article string `json:"article" jsonschema:"the article's id, its slug, or its link on the site"`
	Status  string `json:"status" jsonschema:"published, pending_review or rejected"`
}

type SetStatusOutput struct {
	ID     string `json:"id"`
	Status string `json:"status"`
	Note   string `json:"note"`
}

type ListRevisionsInput struct {
	Article string `json:"article" jsonschema:"the article's id, its slug, or its link on the site"`
	Limit   int    `json:"limit,omitempty" jsonschema:"how many to return, newest first; default 20, at most 50"`
}

type ListRevisionsOutput struct {
	Revisions []RevisionView `json:"revisions"`
}

type RestoreRevisionInput struct {
	Article    string `json:"article" jsonschema:"the article's id, its slug, or its link on the site"`
	RevisionID string `json:"revision_id" jsonschema:"an id from list_article_revisions"`
}
