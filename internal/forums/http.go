package forums

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
	"github.com/google/uuid"
)

// maxRequestBytes bounds a forum request body. A full composer submission
// (ten thread posts, a poll and an attachment) is well under this.
const maxRequestBytes = 64 << 10

const (
	viewerCookieName   = "rt_viewer"
	viewerTokenBytes   = 32
	viewerCookieMaxAge = 30 * 24 * 60 * 60
)

// ForumUseCases is the application capability the forum HTTP routes need.
type ForumUseCases interface {
	Profile(ctx context.Context, actor uuid.UUID) (Profile, error)
	PublicProfile(ctx context.Context, viewer uuid.UUID, handle, tab string, limit int) (PublicProfile, []Post, error)
	SaveProfile(ctx context.Context, actor uuid.UUID, input ProfileInput) (Profile, error)
	SetBanner(ctx context.Context, actor uuid.UUID, image []byte) error
	RemoveBanner(ctx context.Context, actor uuid.UUID) error
	Banner(ctx context.Context, handle string) (Banner, error)
	Feed(ctx context.Context, viewer uuid.UUID, category string, limit int) ([]Post, error)
	Post(ctx context.Context, viewer, postID uuid.UUID) (Post, error)
	Replies(ctx context.Context, viewer, parentID uuid.UUID, limit int) ([]Post, error)
	ArticleReplies(ctx context.Context, viewer, articleID uuid.UUID, sort string, limit, offset int) ([]Post, bool, error)
	ReplyToArticle(ctx context.Context, actor, articleID uuid.UUID, body string) (Post, error)
	EpisodeReplies(ctx context.Context, viewer uuid.UUID, episodeID, sort string, limit, offset int) ([]Post, bool, error)
	ReplyToEpisode(ctx context.Context, actor uuid.UUID, episodeID, body string) (Post, error)
	CreatePost(ctx context.Context, actor uuid.UUID, input NewPost) (Post, error)
	Reply(ctx context.Context, actor, parentID uuid.UUID, body string) (Post, error)
	EditPost(ctx context.Context, actor, postID uuid.UUID, body string, sentiment Sentiment) (Post, error)
	DeletePost(ctx context.Context, actor, postID uuid.UUID) error
	React(ctx context.Context, actor, postID uuid.UUID, kind ReactionKind) error
	Unreact(ctx context.Context, actor, postID uuid.UUID) error
	Repost(ctx context.Context, actor, postID uuid.UUID) error
	Unrepost(ctx context.Context, actor, postID uuid.UUID) error
	Share(ctx context.Context, actor, postID uuid.UUID) error
	RecordView(ctx context.Context, viewer, postID uuid.UUID, token string) error
	Vote(ctx context.Context, actor, pollID, optionID uuid.UUID) error
	Unvote(ctx context.Context, actor, pollID uuid.UUID) error
}

// HTTPHandler owns the HTTP-facing forum routes.
type HTTPHandler struct {
	forum ForumUseCases
	now   func() time.Time
}

// NewHTTPHandler returns a handler backed by forum.
func NewHTTPHandler(forum ForumUseCases) *HTTPHandler {
	return &HTTPHandler{forum: forum, now: time.Now}
}

// PublicRoutes registers the read routes. They are mounted behind optional
// authentication: a signed-out visitor sees the feed, and a signed-in one
// also sees their own reactions, reposts and votes.
func (handler *HTTPHandler) PublicRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/posts", handler.Feed)
	mux.HandleFunc("GET /api/v1/posts/{id}", handler.GetPost)
	mux.HandleFunc("POST /api/v1/posts/{id}/view", handler.View)
	mux.HandleFunc("GET /api/v1/posts/{id}/replies", handler.Replies)
	mux.HandleFunc("GET /api/v1/profiles/{handle}", handler.GetPublicProfile)
	mux.HandleFunc("GET /api/v1/profiles/{handle}/banner", handler.GetBanner)
	mux.HandleFunc("GET /api/v1/articles/{slug}/replies", handler.ArticleReplies)
	mux.HandleFunc("GET /api/v1/episodes/{id}/replies", handler.EpisodeReplies)
}

// Routes registers the routes that require a signed-in account.
func (handler *HTTPHandler) Routes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/me/profile", handler.GetProfile)
	mux.HandleFunc("PUT /api/v1/me/profile", handler.PutProfile)
	mux.HandleFunc("PUT /api/v1/me/profile/banner", handler.PutBanner)
	mux.HandleFunc("DELETE /api/v1/me/profile/banner", handler.DeleteBanner)
	mux.HandleFunc("POST /api/v1/posts", handler.CreatePost)
	mux.HandleFunc("PATCH /api/v1/posts/{id}", handler.EditPost)
	mux.HandleFunc("DELETE /api/v1/posts/{id}", handler.DeletePost)
	mux.HandleFunc("POST /api/v1/posts/{id}/replies", handler.Reply)
	mux.HandleFunc("POST /api/v1/articles/{slug}/replies", handler.ReplyToArticle)
	mux.HandleFunc("POST /api/v1/episodes/{id}/replies", handler.ReplyToEpisode)
	mux.HandleFunc("PUT /api/v1/posts/{id}/reaction", handler.React)
	mux.HandleFunc("DELETE /api/v1/posts/{id}/reaction", handler.Unreact)
	mux.HandleFunc("PUT /api/v1/posts/{id}/repost", handler.Repost)
	mux.HandleFunc("DELETE /api/v1/posts/{id}/repost", handler.Unrepost)
	mux.HandleFunc("POST /api/v1/posts/{id}/share", handler.Share)
	mux.HandleFunc("PUT /api/v1/polls/{id}/vote", handler.Vote)
	mux.HandleFunc("DELETE /api/v1/polls/{id}/vote", handler.Unvote)
}

// V I E W S --------------------------------------- //

type profileView struct {
	Handle      string `json:"handle"`
	AvatarURL   string `json:"avatar_url"`
	DisplayName string `json:"display_name"`
	Bio         string `json:"bio"`
	Location    string `json:"location"`
	BannerURL   string `json:"banner_url"`
}

func bannerURL(handle string, version int64) string {
	if version == 0 {
		return ""
	}
	return fmt.Sprintf("/api/v1/profiles/%s/banner?v=%d", handle, version)
}

func toProfileView(profile Profile) profileView {
	return profileView{
		Handle:      profile.Handle,
		AvatarURL:   profile.AvatarURL,
		DisplayName: profile.DisplayName,
		Bio:         profile.Bio,
		Location:    profile.Location,
		BannerURL:   bannerURL(profile.Handle, profile.BannerVersion),
	}
}

type publicProfileView struct {
	Handle      string    `json:"handle"`
	AvatarURL   string    `json:"avatar_url"`
	DisplayName string    `json:"display_name"`
	Bio         string    `json:"bio"`
	Location    string    `json:"location"`
	JoinedAt    time.Time `json:"joined_at"`
	Posts       int       `json:"posts"`
	BannerURL   string    `json:"banner_url"`
}

type reactionsView struct {
	Like int `json:"like"`
	Bull int `json:"bull"`
	Bear int `json:"bear"`
}

type pollOptionView struct {
	ID    string `json:"id"`
	Label string `json:"label"`
	Votes int    `json:"votes"`
}

type pollView struct {
	ID      string           `json:"id"`
	EndsAt  time.Time        `json:"ends_at"`
	Closed  bool             `json:"closed"`
	Options []pollOptionView `json:"options"`
	MyVote  string           `json:"my_vote"`
}

type postView struct {
	ID         string        `json:"id"`
	ParentID   string        `json:"parent_id"`
	ArticleID  string        `json:"article_id"`
	EpisodeID  string        `json:"episode_id"`
	Handle     string        `json:"handle"`
	AvatarURL  string        `json:"avatar_url"`
	Category   Category      `json:"category"`
	CityLabel  string        `json:"city_label"`
	Sentiment  Sentiment     `json:"sentiment"`
	Body       string        `json:"body"`
	Embed      *Embed        `json:"embed"`
	CreatedAt  time.Time     `json:"created_at"`
	Edited     bool          `json:"edited"`
	Reactions  reactionsView `json:"reactions"`
	Replies    int           `json:"replies"`
	Reposts    int           `json:"reposts"`
	Shares     int           `json:"shares"`
	Views      int           `json:"views"`
	MyReaction ReactionKind  `json:"my_reaction"`
	Reposted   bool          `json:"reposted"`
	Mine       bool          `json:"mine"`
	Poll       *pollView     `json:"poll"`
}

func toPostView(post Post, viewer uuid.UUID, now time.Time) postView {
	view := postView{
		ID:         post.ID.String(),
		Handle:     post.Handle,
		AvatarURL:  post.AvatarURL,
		Category:   post.Category,
		CityLabel:  post.CityLabel,
		Sentiment:  post.Sentiment,
		Body:       post.Body,
		Embed:      post.Embed,
		CreatedAt:  post.CreatedAt,
		Edited:     post.UpdatedAt.Sub(post.CreatedAt) > time.Second,
		Reactions:  reactionsView{Like: post.Reactions.Like, Bull: post.Reactions.Bull, Bear: post.Reactions.Bear},
		Replies:    post.Replies,
		Reposts:    post.Reposts,
		Shares:     post.Shares,
		Views:      post.Views,
		MyReaction: post.MyReaction,
		Reposted:   post.Reposted,
		Mine:       viewer != uuid.Nil && viewer == post.AuthorID,
		EpisodeID:  post.EpisodeID,
	}
	if post.ParentID != uuid.Nil {
		view.ParentID = post.ParentID.String()
	}
	if post.ArticleID != uuid.Nil {
		view.ArticleID = post.ArticleID.String()
	}
	if post.Poll != nil {
		view.Poll = toPollView(*post.Poll, now)
	}
	return view
}

func toPollView(poll Poll, now time.Time) *pollView {
	view := &pollView{ID: poll.ID.String(), EndsAt: poll.EndsAt, Closed: !now.Before(poll.EndsAt)}
	if poll.MyVote != uuid.Nil {
		view.MyVote = poll.MyVote.String()
	}
	for _, option := range poll.Options {
		view.Options = append(view.Options, pollOptionView{ID: option.ID.String(), Label: option.Label, Votes: option.Votes})
	}
	return view
}

func (handler *HTTPHandler) toPostViews(posts []Post, viewer uuid.UUID) []postView {
	now := handler.now()
	views := make([]postView, 0, len(posts))
	for _, post := range posts {
		views = append(views, toPostView(post, viewer, now))
	}
	return views
}

// R E Q U E S T S --------------------------------- //

type profileRequest struct {
	Handle      string  `json:"handle"`
	AvatarURL   string  `json:"avatar_url"`
	DisplayName *string `json:"display_name"`
	Bio         *string `json:"bio"`
	Location    *string `json:"location"`
}

type pollRequest struct {
	Options       []string `json:"options"`
	DurationHours int      `json:"duration_hours"`
}

type createPostRequest struct {
	Category  Category     `json:"category"`
	CityLabel string       `json:"city_label"`
	Sentiment Sentiment    `json:"sentiment"`
	Body      string       `json:"body"`
	Embed     *Embed       `json:"embed"`
	Poll      *pollRequest `json:"poll"`
	Thread    []string     `json:"thread"`
}

type editPostRequest struct {
	Body      string    `json:"body"`
	Sentiment Sentiment `json:"sentiment"`
}

type replyRequest struct {
	Body string `json:"body"`
}

type reactionRequest struct {
	Kind ReactionKind `json:"kind"`
}

type voteRequest struct {
	OptionID string `json:"option_id"`
}

// R O U T E S ------------------------------------- //

// Feed handles GET /api/v1/posts?category=&limit=.
func (handler *HTTPHandler) Feed(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	posts, err := handler.forum.Feed(r.Context(), viewer, r.URL.Query().Get("category"), limit)
	if err != nil {
		writeForumError(w, "list feed", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"posts": handler.toPostViews(posts, viewer)})
}

// GetPost handles GET /api/v1/posts/{id}.
func (handler *HTTPHandler) GetPost(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	postID, ok := pathID(w, r)
	if !ok {
		return
	}
	post, err := handler.forum.Post(r.Context(), viewer, postID)
	if err != nil {
		writeForumError(w, "get post", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"post": toPostView(post, viewer, handler.now())})
}

// Replies handles GET /api/v1/posts/{id}/replies.
func (handler *HTTPHandler) Replies(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	postID, ok := pathID(w, r)
	if !ok {
		return
	}
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	posts, err := handler.forum.Replies(r.Context(), viewer, postID, limit)
	if err != nil {
		writeForumError(w, "list replies", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"replies": handler.toPostViews(posts, viewer)})
}

// ArticleReplies handles GET /api/v1/articles/{slug}/replies?sort=&limit=&offset=:
// a page of the takes on a story, Top (by engagement) or Latest.
func (handler *HTTPHandler) ArticleReplies(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	articleID, ok := articleIDFromPath(w, r)
	if !ok {
		return
	}
	query := r.URL.Query()
	limit, _ := strconv.Atoi(query.Get("limit"))
	offset := 0
	if raw := query.Get("offset"); raw != "" {
		parsed, err := strconv.Atoi(raw)
		if err != nil {
			writeError(w, http.StatusBadRequest, "offset must be a number")
			return
		}
		offset = parsed
	}
	posts, hasMore, err := handler.forum.ArticleReplies(r.Context(), viewer, articleID, query.Get("sort"), limit, offset)
	if err != nil {
		writeForumError(w, "list article replies", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"replies": handler.toPostViews(posts, viewer), "has_more": hasMore})
}

func (handler *HTTPHandler) GetPublicProfile(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	profile, posts, err := handler.forum.PublicProfile(r.Context(), viewer, r.PathValue("handle"), r.URL.Query().Get("tab"), limit)
	if err != nil {
		writeForumError(w, "get public profile", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"profile": publicProfileView{
			Handle:      profile.Handle,
			AvatarURL:   profile.AvatarURL,
			DisplayName: profile.DisplayName,
			Bio:         profile.Bio,
			Location:    profile.Location,
			JoinedAt:    profile.JoinedAt,
			Posts:       profile.Posts,
			BannerURL:   bannerURL(profile.Handle, profile.BannerVersion),
		},
		"posts": handler.toPostViews(posts, viewer),
	})
}

func (handler *HTTPHandler) GetProfile(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	profile, err := handler.forum.Profile(r.Context(), actor)
	if err != nil {
		writeForumError(w, "get profile", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"profile": toProfileView(profile)})
}

func (handler *HTTPHandler) PutProfile(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	var request profileRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	profile, err := handler.forum.SaveProfile(r.Context(), actor, ProfileInput{
		Handle:      request.Handle,
		AvatarURL:   request.AvatarURL,
		DisplayName: request.DisplayName,
		Bio:         request.Bio,
		Location:    request.Location,
	})
	if err != nil {
		writeForumError(w, "save profile", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"profile": toProfileView(profile)})
}

func (handler *HTTPHandler) PutBanner(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	image, err := io.ReadAll(http.MaxBytesReader(w, r.Body, MaxBannerBytes+1))
	if err != nil {
		writeForumError(w, "read banner", ErrInvalidBanner)
		return
	}
	if err := handler.forum.SetBanner(r.Context(), actor, image); err != nil {
		writeForumError(w, "save banner", err)
		return
	}
	profile, err := handler.forum.Profile(r.Context(), actor)
	if err != nil {
		writeForumError(w, "get profile", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"profile": toProfileView(profile)})
}

func (handler *HTTPHandler) DeleteBanner(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	if err := handler.forum.RemoveBanner(r.Context(), actor); err != nil {
		writeForumError(w, "remove banner", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (handler *HTTPHandler) GetBanner(w http.ResponseWriter, r *http.Request) {
	banner, err := handler.forum.Banner(r.Context(), r.PathValue("handle"))
	if err != nil {
		writeForumError(w, "get banner", err)
		return
	}
	w.Header().Set("Content-Type", banner.ContentType)
	w.Header().Set("Cache-Control", "public, max-age=31536000, immutable")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	_, _ = w.Write(banner.Image)
}

// CreatePost handles POST /api/v1/posts.
func (handler *HTTPHandler) CreatePost(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	var request createPostRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	input := NewPost{
		Category:  request.Category,
		CityLabel: request.CityLabel,
		Sentiment: request.Sentiment,
		Body:      request.Body,
		Embed:     request.Embed,
		Thread:    request.Thread,
	}
	if request.Poll != nil {
		input.Poll = &NewPoll{Options: request.Poll.Options, Duration: time.Duration(request.Poll.DurationHours) * time.Hour}
	}
	post, err := handler.forum.CreatePost(r.Context(), actor, input)
	if err != nil {
		writeForumError(w, "create post", err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"post": toPostView(post, actor, handler.now())})
}

// EditPost handles PATCH /api/v1/posts/{id}. Only the author may edit.
func (handler *HTTPHandler) EditPost(w http.ResponseWriter, r *http.Request) {
	actor, postID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	var request editPostRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	post, err := handler.forum.EditPost(r.Context(), actor, postID, request.Body, request.Sentiment)
	if err != nil {
		writeForumError(w, "edit post", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"post": toPostView(post, actor, handler.now())})
}

// DeletePost handles DELETE /api/v1/posts/{id}. Only the author may delete.
func (handler *HTTPHandler) DeletePost(w http.ResponseWriter, r *http.Request) {
	actor, postID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	if err := handler.forum.DeletePost(r.Context(), actor, postID); err != nil {
		writeForumError(w, "delete post", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// Reply handles POST /api/v1/posts/{id}/replies.
func (handler *HTTPHandler) Reply(w http.ResponseWriter, r *http.Request) {
	actor, postID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	var request replyRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	post, err := handler.forum.Reply(r.Context(), actor, postID, request.Body)
	if err != nil {
		writeForumError(w, "reply", err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"post": toPostView(post, actor, handler.now())})
}

// ReplyToArticle handles POST /api/v1/articles/{slug}/replies: a new take on
// a published story.
func (handler *HTTPHandler) ReplyToArticle(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	articleID, ok := articleIDFromPath(w, r)
	if !ok {
		return
	}
	var request replyRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	post, err := handler.forum.ReplyToArticle(r.Context(), actor, articleID, request.Body)
	if err != nil {
		writeForumError(w, "reply to article", err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"post": toPostView(post, actor, handler.now())})
}

func (handler *HTTPHandler) EpisodeReplies(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	query := r.URL.Query()
	limit, _ := strconv.Atoi(query.Get("limit"))
	offset := 0
	if raw := query.Get("offset"); raw != "" {
		parsed, err := strconv.Atoi(raw)
		if err != nil {
			writeError(w, http.StatusBadRequest, "offset must be a number")
			return
		}
		offset = parsed
	}
	posts, hasMore, err := handler.forum.EpisodeReplies(r.Context(), viewer, r.PathValue("id"), query.Get("sort"), limit, offset)
	if err != nil {
		writeForumError(w, "list episode replies", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"replies": handler.toPostViews(posts, viewer), "has_more": hasMore})
}

func (handler *HTTPHandler) ReplyToEpisode(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	var request replyRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	post, err := handler.forum.ReplyToEpisode(r.Context(), actor, r.PathValue("id"), request.Body)
	if err != nil {
		writeForumError(w, "reply to episode", err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"post": toPostView(post, actor, handler.now())})
}

// React handles PUT /api/v1/posts/{id}/reaction.
func (handler *HTTPHandler) React(w http.ResponseWriter, r *http.Request) {
	actor, postID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	var request reactionRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	handler.respondPost(w, r, actor, postID, handler.forum.React(r.Context(), actor, postID, request.Kind))
}

// Unreact handles DELETE /api/v1/posts/{id}/reaction.
func (handler *HTTPHandler) Unreact(w http.ResponseWriter, r *http.Request) {
	actor, postID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	handler.respondPost(w, r, actor, postID, handler.forum.Unreact(r.Context(), actor, postID))
}

// Repost handles PUT /api/v1/posts/{id}/repost.
func (handler *HTTPHandler) Repost(w http.ResponseWriter, r *http.Request) {
	actor, postID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	handler.respondPost(w, r, actor, postID, handler.forum.Repost(r.Context(), actor, postID))
}

// Unrepost handles DELETE /api/v1/posts/{id}/repost.
func (handler *HTTPHandler) Unrepost(w http.ResponseWriter, r *http.Request) {
	actor, postID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	handler.respondPost(w, r, actor, postID, handler.forum.Unrepost(r.Context(), actor, postID))
}

// Share handles POST /api/v1/posts/{id}/share.
func (handler *HTTPHandler) Share(w http.ResponseWriter, r *http.Request) {
	actor, postID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	handler.respondPost(w, r, actor, postID, handler.forum.Share(r.Context(), actor, postID))
}

// View handles POST /api/v1/posts/{id}/view. A browser counts once per post:
// its viewer cookie is minted on the first view and read on every later one.
func (handler *HTTPHandler) View(w http.ResponseWriter, r *http.Request) {
	postID, ok := pathID(w, r)
	if !ok {
		return
	}
	token, err := handler.viewerToken(w, r)
	if err != nil {
		writeForumError(w, "mint viewer token", err)
		return
	}
	viewer, _ := accounts.UserID(r.Context())
	handler.respondPost(w, r, viewer, postID, handler.forum.RecordView(r.Context(), viewer, postID, token))
}

func (handler *HTTPHandler) viewerToken(w http.ResponseWriter, r *http.Request) (string, error) {
	if cookie, err := r.Cookie(viewerCookieName); err == nil && validViewerToken(cookie.Value) {
		return cookie.Value, nil
	}
	raw := make([]byte, viewerTokenBytes)
	if _, err := rand.Read(raw); err != nil {
		return "", err
	}
	token := hex.EncodeToString(raw)
	http.SetCookie(w, &http.Cookie{
		Name:     viewerCookieName,
		Value:    token,
		Path:     "/",
		MaxAge:   viewerCookieMaxAge,
		HttpOnly: true,
		Secure:   r.TLS != nil || r.Header.Get("X-Forwarded-Proto") == "https",
		SameSite: http.SameSiteLaxMode,
	})
	return token, nil
}

func validViewerToken(token string) bool {
	return len(token) == viewerTokenBytes*2 && strings.Trim(token, "0123456789abcdef") == ""
}

// Vote handles PUT /api/v1/polls/{id}/vote.
func (handler *HTTPHandler) Vote(w http.ResponseWriter, r *http.Request) {
	actor, pollID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	var request voteRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	optionID, err := uuid.Parse(request.OptionID)
	if err != nil {
		writeError(w, http.StatusBadRequest, "option_id must be a UUID")
		return
	}
	if err := handler.forum.Vote(r.Context(), actor, pollID, optionID); err != nil {
		writeForumError(w, "vote", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// Unvote handles DELETE /api/v1/polls/{id}/vote.
func (handler *HTTPHandler) Unvote(w http.ResponseWriter, r *http.Request) {
	actor, pollID, ok := actorAndPathID(w, r)
	if !ok {
		return
	}
	if err := handler.forum.Unvote(r.Context(), actor, pollID); err != nil {
		writeForumError(w, "unvote", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// respondPost answers an interaction with the post's fresh counts, so the
// client can reconcile its optimistic update with the server's truth.
func (handler *HTTPHandler) respondPost(w http.ResponseWriter, r *http.Request, actor, postID uuid.UUID, err error) {
	if err != nil {
		writeForumError(w, "post interaction", err)
		return
	}
	post, err := handler.forum.Post(r.Context(), actor, postID)
	if err != nil {
		writeForumError(w, "get post", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"post": toPostView(post, actor, handler.now())})
}

// H E L P E R S ----------------------------------- //

func requireActor(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	actor, ok := accounts.UserID(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
	}
	return actor, ok
}

func pathID(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	id, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		writeError(w, http.StatusBadRequest, "id must be a UUID")
		return uuid.Nil, false
	}
	return id, true
}

// articleIDFromPath reads the article id off the {slug} path value, the
// same way GET /api/v1/articles/{slug} does, so a story's discussion link
// keeps working after a headline edit.
func articleIDFromPath(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	id, ok := articles.IDFromSlug(r.PathValue("slug"))
	if !ok {
		writeError(w, http.StatusNotFound, "not found")
	}
	return id, ok
}

func actorAndPathID(w http.ResponseWriter, r *http.Request) (uuid.UUID, uuid.UUID, bool) {
	actor, ok := requireActor(w, r)
	if !ok {
		return uuid.Nil, uuid.Nil, false
	}
	id, ok := pathID(w, r)
	return actor, id, ok
}

func decodeJSON(w http.ResponseWriter, r *http.Request, target any) bool {
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxRequestBytes))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(target); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON request")
		return false
	}
	if err := decoder.Decode(&struct{}{}); err != io.EOF {
		writeError(w, http.StatusBadRequest, "request body must contain one JSON object")
		return false
	}
	return true
}

// writeForumError maps a domain error to its status. Validation messages
// are written for people and safe to return; anything unexpected is logged
// and answered with a generic 500.
func writeForumError(w http.ResponseWriter, action string, err error) {
	switch {
	case errors.Is(err, ErrInvalidProfile), errors.Is(err, ErrInvalidBanner), errors.Is(err, ErrInvalidPost), errors.Is(err, ErrInvalidPoll),
		errors.Is(err, ErrInvalidEmbed), errors.Is(err, ErrInvalidQuery):
		writeError(w, http.StatusBadRequest, err.Error())
	case errors.Is(err, ErrForbidden):
		writeError(w, http.StatusForbidden, err.Error())
	case errors.Is(err, ErrNotFound):
		writeError(w, http.StatusNotFound, "not found")
	case errors.Is(err, ErrHandleTaken), errors.Is(err, ErrProfileMissing), errors.Is(err, ErrPollClosed):
		writeError(w, http.StatusConflict, err.Error())
	default:
		slog.Error("Forum request failed", "action", action, "error", err)
		writeError(w, http.StatusInternalServerError, "something went wrong")
	}
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}

func writeError(w http.ResponseWriter, status int, message string) {
	writeJSON(w, status, map[string]string{"error": message})
}
