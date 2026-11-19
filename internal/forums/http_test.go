package forums

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

// useCasesStub embeds the interface so each test only overrides what it
// exercises; calling anything else panics, which fails the test loudly.
type useCasesStub struct {
	ForumUseCases
	post      Post
	err       error
	created   NewPost
	editActor uuid.UUID
	deleted   uuid.UUID
	feedUser  uuid.UUID
	articleID uuid.UUID
	episodeID string
	sort      string
	offset    int
	more      bool
	body      string
}

func (stub *useCasesStub) ArticleReplies(_ context.Context, viewer, articleID uuid.UUID, sort string, _, offset int) ([]Post, bool, error) {
	stub.feedUser, stub.articleID, stub.sort, stub.offset = viewer, articleID, sort, offset
	return []Post{stub.post}, stub.more, stub.err
}
func (stub *useCasesStub) ReplyToArticle(_ context.Context, actor, articleID uuid.UUID, body string) (Post, error) {
	stub.editActor, stub.articleID, stub.body = actor, articleID, body
	return stub.post, stub.err
}

func (stub *useCasesStub) EpisodeReplies(_ context.Context, viewer uuid.UUID, episodeID, sort string, _, offset int) ([]Post, bool, error) {
	stub.feedUser, stub.episodeID, stub.sort, stub.offset = viewer, episodeID, sort, offset
	return []Post{stub.post}, stub.more, stub.err
}
func (stub *useCasesStub) ReplyToEpisode(_ context.Context, actor uuid.UUID, episodeID, body string) (Post, error) {
	stub.editActor, stub.episodeID, stub.body = actor, episodeID, body
	return stub.post, stub.err
}

func (stub *useCasesStub) Feed(_ context.Context, viewer uuid.UUID, _ string, _ int) ([]Post, error) {
	stub.feedUser = viewer
	return []Post{stub.post}, stub.err
}
func (stub *useCasesStub) PublicProfile(_ context.Context, viewer uuid.UUID, handle, _ string, _ int) (PublicProfile, []Post, error) {
	stub.feedUser = viewer
	return PublicProfile{Handle: handle, JoinedAt: fixedNow, Posts: 1}, []Post{stub.post}, stub.err
}
func (stub *useCasesStub) Banner(context.Context, string) (Banner, error) {
	return Banner{ContentType: "image/png", Image: []byte("png-bytes")}, stub.err
}
func (stub *useCasesStub) SetBanner(_ context.Context, _ uuid.UUID, image []byte) error {
	stub.body = string(image)
	return stub.err
}
func (stub *useCasesStub) Profile(context.Context, uuid.UUID) (Profile, error) {
	return Profile{Handle: "jason", BannerVersion: 42}, stub.err
}
func (stub *useCasesStub) Post(context.Context, uuid.UUID, uuid.UUID) (Post, error) {
	return stub.post, stub.err
}
func (stub *useCasesStub) CreatePost(_ context.Context, _ uuid.UUID, input NewPost) (Post, error) {
	stub.created = input
	return stub.post, stub.err
}
func (stub *useCasesStub) EditPost(_ context.Context, actor, _ uuid.UUID, _ string, _ Sentiment) (Post, error) {
	stub.editActor = actor
	return stub.post, stub.err
}
func (stub *useCasesStub) DeletePost(_ context.Context, _ uuid.UUID, postID uuid.UUID) error {
	stub.deleted = postID
	return stub.err
}
func (stub *useCasesStub) React(context.Context, uuid.UUID, uuid.UUID, ReactionKind) error {
	return stub.err
}

func serve(t *testing.T, stub *useCasesStub, actor uuid.UUID, method, target, body string) *httptest.ResponseRecorder {
	t.Helper()
	handler := NewHTTPHandler(stub)
	handler.now = func() time.Time { return fixedNow }
	mux := http.NewServeMux()
	handler.PublicRoutes(mux)
	handler.Routes(mux)

	request := httptest.NewRequest(method, target, strings.NewReader(body))
	if actor != uuid.Nil {
		request = request.WithContext(accounts.WithUserID(request.Context(), actor))
	}
	response := httptest.NewRecorder()
	mux.ServeHTTP(response, request)
	return response
}

func TestWritesRequireAuthentication(t *testing.T) {
	postID := uuid.NewString()
	routes := []struct{ method, target, body string }{
		{http.MethodPost, "/api/v1/posts", `{}`},
		{http.MethodPatch, "/api/v1/posts/" + postID, `{"body":"x"}`},
		{http.MethodDelete, "/api/v1/posts/" + postID, ``},
		{http.MethodPut, "/api/v1/posts/" + postID + "/reaction", `{"kind":"like"}`},
		{http.MethodPut, "/api/v1/polls/" + postID + "/vote", `{"option_id":"` + postID + `"}`},
		{http.MethodPut, "/api/v1/me/profile", `{"handle":"dana"}`},
		{http.MethodPost, "/api/v1/articles/phoenix-rents-" + postID + "/replies", `{"body":"x"}`},
	}
	for _, route := range routes {
		t.Run(route.method+" "+route.target, func(t *testing.T) {
			response := serve(t, &useCasesStub{}, uuid.Nil, route.method, route.target, route.body)
			if response.Code != http.StatusUnauthorized {
				t.Fatalf("status = %d, want 401", response.Code)
			}
		})
	}
}

func TestErrorStatusMapping(t *testing.T) {
	tests := []struct {
		err  error
		want int
	}{
		{ErrForbidden, http.StatusForbidden},
		{ErrNotFound, http.StatusNotFound},
		{ErrInvalidPost, http.StatusBadRequest},
		{ErrPollClosed, http.StatusConflict},
		{ErrProfileMissing, http.StatusConflict},
		{context.DeadlineExceeded, http.StatusInternalServerError},
	}
	for _, test := range tests {
		t.Run(test.err.Error(), func(t *testing.T) {
			response := serve(t, &useCasesStub{err: test.err}, uuid.New(), http.MethodPatch, "/api/v1/posts/"+uuid.NewString(), `{"body":"x"}`)
			if response.Code != test.want {
				t.Fatalf("status = %d, want %d", response.Code, test.want)
			}
			if test.want == http.StatusInternalServerError && strings.Contains(response.Body.String(), "deadline") {
				t.Fatal("internal error detail leaked into the response")
			}
		})
	}
}

func TestEditUsesAuthenticatedActor(t *testing.T) {
	actor := uuid.New()
	stub := &useCasesStub{post: Post{ID: uuid.New(), AuthorID: actor, Body: "x"}}
	response := serve(t, stub, actor, http.MethodPatch, "/api/v1/posts/"+stub.post.ID.String(), `{"body":"x","sentiment":"up"}`)
	if response.Code != http.StatusOK {
		t.Fatalf("status = %d: %s", response.Code, response.Body)
	}
	if stub.editActor != actor {
		t.Fatal("edit did not run as the authenticated account")
	}
	var body struct{ Post postView }
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if !body.Post.Mine {
		t.Fatal("author's own post was not marked mine")
	}
}

func TestCreatePostDecodesComposer(t *testing.T) {
	stub := &useCasesStub{post: Post{ID: uuid.New()}}
	body := `{
		"category": "single-family",
		"body": "Would you buy this?",
		"poll": {"options": ["Yes", "No"], "duration_hours": 24},
		"embed": {"kind": "calculation", "calculation": {"price": "412500", "down": "25", "rate": "6.75", "rent": "2450", "tax": "", "ins": ""}},
		"thread": ["Numbers below."]
	}`
	response := serve(t, stub, uuid.New(), http.MethodPost, "/api/v1/posts", body)
	if response.Code != http.StatusCreated {
		t.Fatalf("status = %d: %s", response.Code, response.Body)
	}
	if stub.created.Poll == nil || stub.created.Poll.Duration != 24*time.Hour || len(stub.created.Poll.Options) != 2 {
		t.Fatalf("poll = %+v", stub.created.Poll)
	}
	if stub.created.Embed == nil || stub.created.Embed.Calculation == nil || stub.created.Embed.Calculation.Rent != "2450" {
		t.Fatalf("embed = %+v", stub.created.Embed)
	}
	if len(stub.created.Thread) != 1 {
		t.Fatalf("thread = %v", stub.created.Thread)
	}
}

func TestCreatePostRejectsUnknownFields(t *testing.T) {
	response := serve(t, &useCasesStub{}, uuid.New(), http.MethodPost, "/api/v1/posts", `{"body":"x","author_id":"someone-else"}`)
	if response.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, want 400", response.Code)
	}
}

func TestFeedIsPublicAndNeverMarksMineForVisitors(t *testing.T) {
	stub := &useCasesStub{post: Post{ID: uuid.New(), AuthorID: uuid.New(), CreatedAt: fixedNow, UpdatedAt: fixedNow}}
	response := serve(t, stub, uuid.Nil, http.MethodGet, "/api/v1/posts?category=land", "")
	if response.Code != http.StatusOK {
		t.Fatalf("status = %d", response.Code)
	}
	if stub.feedUser != uuid.Nil {
		t.Fatal("visitor was given an identity")
	}
	var body struct{ Posts []postView }
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if len(body.Posts) != 1 || body.Posts[0].Mine || body.Posts[0].Edited {
		t.Fatalf("posts = %+v", body.Posts)
	}
}

func TestDeleteReturnsNoContent(t *testing.T) {
	stub := &useCasesStub{}
	postID := uuid.New()
	response := serve(t, stub, uuid.New(), http.MethodDelete, "/api/v1/posts/"+postID.String(), "")
	if response.Code != http.StatusNoContent || stub.deleted != postID {
		t.Fatalf("status = %d, deleted = %v", response.Code, stub.deleted)
	}
}

func TestBadPathID(t *testing.T) {
	response := serve(t, &useCasesStub{}, uuid.New(), http.MethodPut, "/api/v1/posts/not-a-uuid/reaction", `{"kind":"like"}`)
	if response.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, want 400", response.Code)
	}
}

func TestPollViewMarksClosed(t *testing.T) {
	view := toPollView(Poll{ID: uuid.New(), EndsAt: fixedNow.Add(-time.Minute)}, fixedNow)
	if !view.Closed || view.MyVote != "" {
		t.Fatalf("view = %+v", view)
	}
}

func TestPublicProfileIsPublic(t *testing.T) {
	stub := &useCasesStub{post: Post{ID: uuid.New(), AuthorID: uuid.New(), CreatedAt: fixedNow, UpdatedAt: fixedNow}}
	response := serve(t, stub, uuid.Nil, http.MethodGet, "/api/v1/profiles/dana_doors", "")
	if response.Code != http.StatusOK {
		t.Fatalf("status = %d", response.Code)
	}
	var body struct {
		Profile publicProfileView
		Posts   []postView
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if body.Profile.Handle != "dana_doors" || body.Profile.Posts != 1 || len(body.Posts) != 1 || body.Posts[0].Mine {
		t.Fatalf("body = %+v", body)
	}

	stub.err = ErrNotFound
	if response := serve(t, stub, uuid.Nil, http.MethodGet, "/api/v1/profiles/nobody", ""); response.Code != http.StatusNotFound {
		t.Fatalf("missing profile status = %d, want 404", response.Code)
	}
}

func TestArticleRepliesIsPublicAndReadsTheSlug(t *testing.T) {
	article := uuid.New()
	stub := &useCasesStub{post: Post{ID: uuid.New(), ArticleID: article, AuthorID: uuid.New(), CreatedAt: fixedNow, UpdatedAt: fixedNow}, more: true}
	response := serve(t, stub, uuid.Nil, http.MethodGet, "/api/v1/articles/phoenix-rents-rise-"+article.String()+"/replies?sort=latest&offset=20", "")
	if response.Code != http.StatusOK {
		t.Fatalf("status = %d: %s", response.Code, response.Body)
	}
	if stub.articleID != article || stub.sort != "latest" || stub.offset != 20 || stub.feedUser != uuid.Nil {
		t.Fatalf("stub = %+v", stub)
	}
	var body struct {
		Replies []postView `json:"replies"`
		HasMore bool       `json:"has_more"`
	}
	if err := json.Unmarshal(response.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if len(body.Replies) != 1 || !body.HasMore || body.Replies[0].ArticleID != article.String() || body.Replies[0].Mine {
		t.Fatalf("body = %+v", body)
	}
}

func TestArticleRepliesBadInput(t *testing.T) {
	tests := []struct {
		name   string
		target string
		want   int
	}{
		{name: "slug without an id", target: "/api/v1/articles/phoenix-rents/replies", want: http.StatusNotFound},
		{name: "offset not a number", target: "/api/v1/articles/" + uuid.NewString() + "/replies?offset=x", want: http.StatusBadRequest},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			if response := serve(t, &useCasesStub{}, uuid.Nil, http.MethodGet, test.target, ""); response.Code != test.want {
				t.Fatalf("status = %d, want %d", response.Code, test.want)
			}
		})
	}
}

func TestReplyToArticleUsesActorAndSlug(t *testing.T) {
	actor, article := uuid.New(), uuid.New()
	stub := &useCasesStub{post: Post{ID: uuid.New(), AuthorID: actor, ArticleID: article}}
	response := serve(t, stub, actor, http.MethodPost, "/api/v1/articles/"+article.String()+"/replies", `{"body":"Mesa leases match this."}`)
	if response.Code != http.StatusCreated {
		t.Fatalf("status = %d: %s", response.Code, response.Body)
	}
	if stub.editActor != actor || stub.articleID != article || stub.body != "Mesa leases match this." {
		t.Fatalf("stub = %+v", stub)
	}
	if !strings.Contains(response.Body.String(), `"mine":true`) {
		t.Fatalf("body = %s, want the new take marked mine", response.Body)
	}
}

func TestReplyToUnpublishedArticleIsNotFound(t *testing.T) {
	stub := &useCasesStub{err: ErrNotFound}
	response := serve(t, stub, uuid.New(), http.MethodPost, "/api/v1/articles/"+uuid.NewString()+"/replies", `{"body":"x"}`)
	if response.Code != http.StatusNotFound {
		t.Fatalf("status = %d, want 404", response.Code)
	}
}

func (stub *useCasesStub) RecordView(_ context.Context, _, _ uuid.UUID, token string) error {
	stub.body = token
	return stub.err
}

func TestViewMintsViewerCookieOnce(t *testing.T) {
	stub := &useCasesStub{post: Post{ID: uuid.New()}}
	mux := http.NewServeMux()
	NewHTTPHandler(stub).PublicRoutes(mux)
	path := "/api/v1/posts/" + stub.post.ID.String() + "/view"

	first := httptest.NewRecorder()
	mux.ServeHTTP(first, httptest.NewRequest(http.MethodPost, path, nil))
	cookies := first.Result().Cookies()
	if first.Code != http.StatusOK || len(cookies) != 1 || cookies[0].Name != viewerCookieName || !cookies[0].HttpOnly {
		t.Fatalf("first view: status %d cookies %v", first.Code, cookies)
	}

	again := httptest.NewRequest(http.MethodPost, path, nil)
	again.AddCookie(cookies[0])
	second := httptest.NewRecorder()
	mux.ServeHTTP(second, again)
	if len(second.Result().Cookies()) != 0 || stub.body != cookies[0].Value {
		t.Fatalf("second view reissued the cookie or used a different token")
	}
}

func TestViewReplacesMalformedViewerCookie(t *testing.T) {
	stub := &useCasesStub{post: Post{ID: uuid.New()}}
	mux := http.NewServeMux()
	NewHTTPHandler(stub).PublicRoutes(mux)
	request := httptest.NewRequest(http.MethodPost, "/api/v1/posts/"+stub.post.ID.String()+"/view", nil)
	request.AddCookie(&http.Cookie{Name: viewerCookieName, Value: "not-a-token"})
	recorder := httptest.NewRecorder()
	mux.ServeHTTP(recorder, request)
	if len(recorder.Result().Cookies()) != 1 {
		t.Fatal("a malformed viewer cookie was accepted")
	}
}

func TestGetBannerServesImageWithImmutableCaching(t *testing.T) {
	rec := serve(t, &useCasesStub{}, uuid.Nil, http.MethodGet, "/api/v1/profiles/jason/banner", "")
	if rec.Code != http.StatusOK || rec.Header().Get("Content-Type") != "image/png" {
		t.Fatalf("got %d %q", rec.Code, rec.Header().Get("Content-Type"))
	}
	if !strings.Contains(rec.Header().Get("Cache-Control"), "immutable") || rec.Header().Get("X-Content-Type-Options") != "nosniff" {
		t.Fatalf("headers %v", rec.Header())
	}
}

func TestGetBannerUnknownHandleIsNotFound(t *testing.T) {
	rec := serve(t, &useCasesStub{err: ErrNotFound}, uuid.Nil, http.MethodGet, "/api/v1/profiles/nobody/banner", "")
	if rec.Code != http.StatusNotFound {
		t.Fatalf("got %d", rec.Code)
	}
}

func TestPutBannerRequiresSignIn(t *testing.T) {
	rec := serve(t, &useCasesStub{}, uuid.Nil, http.MethodPut, "/api/v1/me/profile/banner", "x")
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("got %d", rec.Code)
	}
}

func TestPutBannerReturnsProfileWithVersionedBannerURL(t *testing.T) {
	stub := &useCasesStub{}
	rec := serve(t, stub, uuid.New(), http.MethodPut, "/api/v1/me/profile/banner", "raw-image")
	if rec.Code != http.StatusOK || stub.body != "raw-image" {
		t.Fatalf("got %d, stored %q", rec.Code, stub.body)
	}
	if !strings.Contains(rec.Body.String(), `"banner_url":"/api/v1/profiles/jason/banner?v=42"`) {
		t.Fatalf("body %s", rec.Body.String())
	}
}

func TestPutBannerInvalidImageIsBadRequest(t *testing.T) {
	rec := serve(t, &useCasesStub{err: ErrInvalidBanner}, uuid.New(), http.MethodPut, "/api/v1/me/profile/banner", "x")
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("got %d", rec.Code)
	}
}

func TestEpisodeRepliesIsPublicAndReadsTheEpisodeID(t *testing.T) {
	stub := &useCasesStub{post: Post{ID: uuid.New(), EpisodeID: "dQw4w9WgXcQ", AuthorID: uuid.New(), CreatedAt: fixedNow, UpdatedAt: fixedNow}, more: true}
	response := serve(t, stub, uuid.Nil, http.MethodGet, "/api/v1/episodes/dQw4w9WgXcQ/replies?sort=latest&offset=20", "")
	if response.Code != http.StatusOK {
		t.Fatalf("status = %d: %s", response.Code, response.Body)
	}
	if stub.episodeID != "dQw4w9WgXcQ" || stub.sort != "latest" || stub.offset != 20 || stub.feedUser != uuid.Nil {
		t.Fatalf("stub = %+v", stub)
	}
	var body struct {
		Replies []postView `json:"replies"`
		HasMore bool       `json:"has_more"`
	}
	if err := json.Unmarshal(response.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if len(body.Replies) != 1 || !body.HasMore || body.Replies[0].EpisodeID != "dQw4w9WgXcQ" || body.Replies[0].Mine {
		t.Fatalf("body = %+v", body)
	}
}

func TestEpisodeRepliesDecodesEscapedIDs(t *testing.T) {
	stub := &useCasesStub{post: Post{ID: uuid.New()}}
	response := serve(t, stub, uuid.Nil, http.MethodGet, "/api/v1/episodes/https:%2F%2Fexample.com%2Fa.mp3/replies", "")
	if response.Code != http.StatusOK || stub.episodeID != "https://example.com/a.mp3" {
		t.Fatalf("status = %d, episodeID = %q", response.Code, stub.episodeID)
	}
}

func TestEpisodeRepliesOffsetMustBeANumber(t *testing.T) {
	response := serve(t, &useCasesStub{}, uuid.Nil, http.MethodGet, "/api/v1/episodes/abc/replies?offset=x", "")
	if response.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, want 400", response.Code)
	}
}

func TestReplyToEpisodeUsesActorAndEpisodeID(t *testing.T) {
	actor := uuid.New()
	stub := &useCasesStub{post: Post{ID: uuid.New(), AuthorID: actor, EpisodeID: "abc"}}
	response := serve(t, stub, actor, http.MethodPost, "/api/v1/episodes/abc/replies", `{"body":"Great episode."}`)
	if response.Code != http.StatusCreated {
		t.Fatalf("status = %d: %s", response.Code, response.Body)
	}
	if stub.editActor != actor || stub.episodeID != "abc" || stub.body != "Great episode." {
		t.Fatalf("stub = %+v", stub)
	}
	if !strings.Contains(response.Body.String(), `"mine":true`) {
		t.Fatalf("body = %s, want the new comment marked mine", response.Body)
	}
}

func TestReplyToEpisodeRequiresSignIn(t *testing.T) {
	response := serve(t, &useCasesStub{}, uuid.Nil, http.MethodPost, "/api/v1/episodes/abc/replies", `{"body":"hi"}`)
	if response.Code != http.StatusUnauthorized {
		t.Fatalf("status = %d, want 401", response.Code)
	}
}

func TestReplyToUnknownEpisodeIsNotFound(t *testing.T) {
	stub := &useCasesStub{err: ErrNotFound}
	response := serve(t, stub, uuid.New(), http.MethodPost, "/api/v1/episodes/abc/replies", `{"body":"x"}`)
	if response.Code != http.StatusNotFound {
		t.Fatalf("status = %d, want 404", response.Code)
	}
}
