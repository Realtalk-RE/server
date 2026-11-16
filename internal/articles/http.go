package articles

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"regexp"
	"strings"
	"time"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
)

// defaultListLimit bounds GET /api/v1/articles when no limit is given.
const defaultListLimit = 30

// realTalkByline is the byline every rewritten article is published under.
// The original outlet is credited separately via the outlet/sources_href
// fields - RealTalk's own voice, with the source kept visible.
const realTalkByline = "RealTalk Staff"

// ArticleLister is the application capability the articles-feed HTTP route
// needs. PostgresArticleStore satisfies this directly.
type ArticleLister interface {
	ListPublished(ctx context.Context, limit int) ([]Article, error)
}

// ArticleGetter is the capability the single-article route needs.
// PostgresArticleStore satisfies it too.
type ArticleGetter interface {
	GetPublished(ctx context.Context, id uuid.UUID) (*Article, error)
}

type HTTPHandler struct {
	articles ArticleLister
	article  ArticleGetter // nil when lister can't fetch one article
	review   ArticleReviewer
	editors  *Editors
	pictures PictureStore
	images   ArticleImageReader
}

// ArticleReviewer is the capability the review routes need.
// PostgresArticleStore satisfies it.
type ArticleReviewer interface {
	ListByStatus(ctx context.Context, status Status, limit int) ([]Article, error)
	SetStatus(ctx context.Context, id uuid.UUID, status Status) (bool, error)
	UpdateContent(ctx context.Context, id uuid.UUID, edit ArticleEdit, author EditAuthor) (*Article, error)
}

// EnableReview turns on the review and edit routes, answered only for the
// people editors allows (see Editors).
func (handler *HTTPHandler) EnableReview(review ArticleReviewer, editors *Editors) {
	handler.review = review
	handler.editors = editors
}

// NewHTTPHandler returns a handler backed by lister. If lister can also
// fetch a single article (PostgresArticleStore can), GET
// /api/v1/articles/{slug} is served from it too.
func NewHTTPHandler(lister ArticleLister) *HTTPHandler {
	getter, _ := lister.(ArticleGetter)
	return &HTTPHandler{articles: lister, article: getter}
}

// articleView is the JSON shape of a single article in the
// GET /api/v1/articles response - field names match what the web app's
// NewsFeed/ArticleCard already render, modulo snake_case over the wire.
type articleView struct {
	ID             string    `json:"id"`
	Slug           string    `json:"slug"`
	TopicLabel     string    `json:"topic_label"`
	Headline       string    `json:"headline"`
	Dek            string    `json:"dek"`
	Sentiment      string    `json:"sentiment"`
	SentimentLabel string    `json:"sentiment_label"`
	Author         string    `json:"author"`
	Outlet         string    `json:"outlet"`
	Time           string    `json:"time"`
	SourcesHref    string    `json:"sources_href"`
	Date           string    `json:"date"`
	Body           []Section `json:"body"`
	ReadMinutes    int       `json:"read_minutes"`
}

// Articles handles GET /api/v1/articles. It is mounted outside the
// Clerk-authenticated API mux: the home feed is shown to signed-out
// visitors too, the same way membership pricing is.
func (handler *HTTPHandler) Articles(w http.ResponseWriter, r *http.Request) {
	articles, err := handler.articles.ListPublished(r.Context(), defaultListLimit)
	if err != nil {
		slog.Error("List published articles", "error", err)
		writeArticlesError(w, http.StatusInternalServerError, "could not load articles")
		return
	}

	now := time.Now()
	views := make([]articleView, 0, len(articles))
	for _, article := range articles {
		views = append(views, toArticleView(article, now))
	}

	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(struct {
		Articles []articleView `json:"articles"`
	}{Articles: views})
}

func toArticleView(article Article, now time.Time) articleView {
	return articleView{
		ID:             article.ID.String(),
		Slug:           Slug(article),
		TopicLabel:     article.Topic,
		Headline:       article.Headline,
		Dek:            article.Dek,
		Sentiment:      article.Sentiment,
		SentimentLabel: article.SentimentLabel,
		Author:         realTalkByline,
		Outlet:         article.SourceOutlet,
		Time:           formatRelativeTime(article.PublishedAt, now),
		SourcesHref:    article.SourceURL,
		Date:           article.PublishedAt.Format("Jan 2, 2006"),
		Body:           bodyOrEmpty(article.Body),
		ReadMinutes:    readMinutes(article),
	}
}

func bodyOrEmpty(sections []Section) []Section {
	if sections == nil {
		return []Section{}
	}
	return sections
}

// wordsPerMinute is a plain-reading pace for the "N min read" meta.
const wordsPerMinute = 230

// readMinutes estimates the story's read time, never under one minute.
func readMinutes(article Article) int {
	words := len(strings.Fields(article.Headline)) + len(strings.Fields(article.Dek))
	for _, section := range article.Body {
		for _, block := range section.Parts {
			words += len(strings.Fields(block.Heading)) + len(strings.Fields(block.Text))
		}
	}
	minutes := (words + wordsPerMinute - 1) / wordsPerMinute
	if minutes < 1 {
		minutes = 1
	}
	return minutes
}

// Article handles GET /api/v1/articles/{slug}. Public like the feed, and
// published rows only: an unknown or pending-review article is a 404. The
// slug only needs to end in the article's id (see Slug), so a link keeps
// working after a headline edit.
func (handler *HTTPHandler) Article(w http.ResponseWriter, r *http.Request) {
	if handler.article == nil {
		writeArticlesError(w, http.StatusNotFound, "article not found")
		return
	}
	id, ok := IDFromSlug(r.PathValue("slug"))
	if !ok {
		writeArticlesError(w, http.StatusNotFound, "article not found")
		return
	}
	article, err := handler.article.GetPublished(r.Context(), id)
	if err != nil {
		slog.Error("Get published article", "error", err)
		writeArticlesError(w, http.StatusInternalServerError, "could not load article")
		return
	}
	if article == nil {
		writeArticlesError(w, http.StatusNotFound, "article not found")
		return
	}

	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(struct {
		Article articleView `json:"article"`
	}{Article: toArticleView(*article, time.Now())})
}

var slugUnsafe = regexp.MustCompile(`[^a-z0-9]+`)

// maxSlugWords keeps a headline slug readable in a link.
const maxSlugWords = 8

// Slug is an article's URL name: the headline's first few words, then its
// id ("phoenix-rents-rise-for-a-fourth-month-<uuid>"). The id is what
// identifies the article; the words are for people reading the link.
func Slug(article Article) string {
	words := strings.Fields(strings.Trim(slugUnsafe.ReplaceAllString(strings.ToLower(article.Headline), " "), " "))
	if len(words) > maxSlugWords {
		words = words[:maxSlugWords]
	}
	if len(words) == 0 {
		return article.ID.String()
	}
	return strings.Join(words, "-") + "-" + article.ID.String()
}

// IDFromSlug reads the article id off the end of a slug. A bare id is a
// valid slug too, so old /news/<id> links still resolve.
func IDFromSlug(slug string) (uuid.UUID, bool) {
	const idLength = 36
	if len(slug) < idLength {
		return uuid.UUID{}, false
	}
	tail := slug[len(slug)-idLength:]
	if len(slug) > idLength && slug[len(slug)-idLength-1] != '-' {
		return uuid.UUID{}, false
	}
	id, err := uuid.Parse(tail)
	return id, err == nil
}

// formatRelativeTime renders the same short relative style the mocked feed
// data used ("2h", "5h"), falling back to a day count once it's been more
// than a day.
func formatRelativeTime(published, now time.Time) string {
	elapsed := now.Sub(published)
	switch {
	case elapsed < time.Hour:
		minutes := int(elapsed.Minutes())
		if minutes < 1 {
			minutes = 1
		}
		return fmt.Sprintf("%dm", minutes)
	case elapsed < 24*time.Hour:
		return fmt.Sprintf("%dh", int(elapsed.Hours()))
	default:
		return fmt.Sprintf("%dd", int(elapsed.Hours())/24)
	}
}

func writeArticlesError(w http.ResponseWriter, status int, message string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": message})
}

// reviewListLimit caps one page of the review queue.
const reviewListLimit = 100

// maxReviewBytes bounds a review request body ({"status": "..."}).
const maxReviewBytes = 1 << 10

// reviewView is one article in the review queue: the public shape plus its
// status, so the page can show where it sits.
type reviewView struct {
	articleView
	Status string `json:"status"`
}

// isReviewer reports whether the request's person may review and edit
// articles.
func (handler *HTTPHandler) isReviewer(r *http.Request) bool {
	return handler.review != nil && handler.editors.Allowed(r.Context())
}

// Editor handles GET /api/v1/review/me: {"editor": true} when the signed-in
// person may edit articles, so the article page knows to show Edit. It
// never answers 403; false is the answer for everyone else.
func (handler *HTTPHandler) Editor(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]bool{"editor": handler.isReviewer(r)})
}

// maxEditBytes bounds an edit request body (a whole story).
const maxEditBytes = 1 << 20

// editRequest is the JSON body of PUT /api/v1/review/articles/{id}/content.
type editRequest struct {
	Topic    string    `json:"topic"`
	Headline string    `json:"headline"`
	Dek      string    `json:"dek"`
	Body     []Section `json:"body"`
}

// Edit handles PUT /api/v1/review/articles/{id}/content: an editor saves new
// words for a story from the article page. It answers the article as saved,
// whose slug changes with its headline.
func (handler *HTTPHandler) Edit(w http.ResponseWriter, r *http.Request) {
	if !handler.isReviewer(r) {
		writeArticlesError(w, http.StatusForbidden, "not an editor")
		return
	}
	id, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		writeArticlesError(w, http.StatusNotFound, "article not found")
		return
	}
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxEditBytes))
	decoder.DisallowUnknownFields()
	var body editRequest
	if err := decoder.Decode(&body); err != nil || !errors.Is(decoder.Decode(&struct{}{}), io.EOF) {
		writeArticlesError(w, http.StatusBadRequest, "invalid edit")
		return
	}
	edit, err := CleanEdit(ArticleEdit{Topic: body.Topic, Headline: body.Headline, Dek: body.Dek, Body: body.Body})
	var invalid ErrInvalidEdit
	if errors.As(err, &invalid) {
		writeArticlesError(w, http.StatusBadRequest, invalid.Reason)
		return
	}
	clerkUserID, _ := accounts.ClerkUserID(r.Context())
	saved, err := handler.review.UpdateContent(r.Context(), id, edit, EditAuthor{ClerkUserID: clerkUserID, Via: EditedOnSite})
	if err != nil {
		slog.Error("Update article content", "error", err)
		writeArticlesError(w, http.StatusInternalServerError, "could not save article")
		return
	}
	if saved == nil {
		writeArticlesError(w, http.StatusNotFound, "article not found")
		return
	}
	slog.Info("Article edited", "article_id", id.String())
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(struct {
		Article reviewView `json:"article"`
	}{Article: reviewView{articleView: toArticleView(*saved, time.Now()), Status: string(saved.Status)}})
}

// ReviewQueue handles GET /api/v1/review/articles?status=pending_review.
// Signed-in non-reviewers get 403, which the web page reads as "not for you".
func (handler *HTTPHandler) ReviewQueue(w http.ResponseWriter, r *http.Request) {
	if !handler.isReviewer(r) {
		writeArticlesError(w, http.StatusForbidden, "not a reviewer")
		return
	}
	statusParam := r.URL.Query().Get("status")
	if statusParam == "" {
		statusParam = string(StatusPendingReview)
	}
	status, err := ParseStatus(statusParam)
	if err != nil {
		writeArticlesError(w, http.StatusBadRequest, "invalid status")
		return
	}
	list, err := handler.review.ListByStatus(r.Context(), status, reviewListLimit)
	if err != nil {
		slog.Error("List articles for review", "error", err)
		writeArticlesError(w, http.StatusInternalServerError, "could not load articles")
		return
	}

	now := time.Now()
	views := make([]reviewView, 0, len(list))
	for _, article := range list {
		views = append(views, reviewView{articleView: toArticleView(article, now), Status: string(article.Status)})
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(struct {
		Articles []reviewView `json:"articles"`
	}{Articles: views})
}

// Review handles PATCH /api/v1/review/articles/{id} with {"status": "..."}:
// publish, reject, or send an article back to the queue.
func (handler *HTTPHandler) Review(w http.ResponseWriter, r *http.Request) {
	if !handler.isReviewer(r) {
		writeArticlesError(w, http.StatusForbidden, "not a reviewer")
		return
	}
	id, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		writeArticlesError(w, http.StatusNotFound, "article not found")
		return
	}
	status, err := decodeReviewStatus(w, r)
	if err != nil {
		writeArticlesError(w, http.StatusBadRequest, "invalid status")
		return
	}
	found, err := handler.review.SetStatus(r.Context(), id, status)
	if err != nil {
		slog.Error("Set article status", "error", err)
		writeArticlesError(w, http.StatusInternalServerError, "could not update article")
		return
	}
	if !found {
		writeArticlesError(w, http.StatusNotFound, "article not found")
		return
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]string{"id": id.String(), "status": string(status)})
}

func decodeReviewStatus(w http.ResponseWriter, r *http.Request) (Status, error) {
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxReviewBytes))
	decoder.DisallowUnknownFields()
	var body struct {
		Status string `json:"status"`
	}
	if err := decoder.Decode(&body); err != nil {
		return "", err
	}
	if !errors.Is(decoder.Decode(&struct{}{}), io.EOF) {
		return "", ErrInvalidStatus
	}
	return ParseStatus(body.Status)
}
