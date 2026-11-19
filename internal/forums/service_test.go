package forums

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
)

// storeStub records what the service hands the store. Unused methods
// return zero values.
type storeStub struct {
	viewKey     string
	created     []PostRecord
	poll        *PollRecord
	post        Post
	getErr      error
	createErr   error
	updateErr   error
	updated     PostEdit
	reaction    ReactionKind
	voteOption  uuid.UUID
	voteAt      time.Time
	profile     Profile
	feedQuery   FeedQuery
	replyLimit  int
	deletedPost uuid.UUID
	articleQ    ArticlePostsQuery
	episodeQ    EpisodePostsQuery
	articleRows []Post
	taken       map[string]bool // handles other accounts hold
	tried       []string        // handles CreateProfile was asked for
	banner      Banner
	bannerGone  bool
}

func (stub *storeStub) GetProfile(context.Context, uuid.UUID) (Profile, error) {
	if stub.profile.Handle == "" {
		return Profile{}, ErrNotFound
	}
	return stub.profile, nil
}
func (stub *storeStub) CreateProfile(_ context.Context, profile Profile) error {
	stub.tried = append(stub.tried, profile.Handle)
	if stub.taken[profile.Handle] {
		return ErrHandleTaken
	}
	if stub.profile.Handle == "" {
		stub.profile = profile
	}
	return nil
}
func (stub *storeStub) GetPublicProfile(_ context.Context, handle string) (PublicProfile, error) {
	if handle != stub.profile.Handle {
		return PublicProfile{}, ErrNotFound
	}
	return PublicProfile{Handle: handle, Posts: 3}, nil
}
func (stub *storeStub) SetBanner(_ context.Context, _ uuid.UUID, banner Banner) error {
	stub.banner = banner
	return nil
}
func (stub *storeStub) DeleteBanner(context.Context, uuid.UUID) error {
	stub.bannerGone = true
	return nil
}
func (stub *storeStub) GetBanner(_ context.Context, handle string) (Banner, error) {
	if handle != stub.profile.Handle || stub.banner.ContentType == "" {
		return Banner{}, ErrNotFound
	}
	return stub.banner, nil
}
func (stub *storeStub) UpsertProfile(_ context.Context, profile Profile) error {
	stub.profile = profile
	return nil
}
func (stub *storeStub) CreatePosts(_ context.Context, _ uuid.UUID, posts []PostRecord, poll *PollRecord) error {
	stub.created = posts
	stub.poll = poll
	return stub.createErr
}
func (stub *storeStub) GetPost(_ context.Context, _ uuid.UUID, postID uuid.UUID) (Post, error) {
	if stub.getErr != nil {
		return Post{}, stub.getErr
	}
	post := stub.post
	if post.ID == uuid.Nil {
		post.ID = postID
	}
	return post, nil
}
func (stub *storeStub) ListFeed(_ context.Context, _ uuid.UUID, query FeedQuery) ([]Post, error) {
	stub.feedQuery = query
	return nil, nil
}
func (stub *storeStub) ListReplies(_ context.Context, _ uuid.UUID, _ uuid.UUID, limit int) ([]Post, error) {
	stub.replyLimit = limit
	return nil, nil
}
func (stub *storeStub) ListArticlePosts(_ context.Context, _ uuid.UUID, query ArticlePostsQuery) ([]Post, error) {
	stub.articleQ = query
	return stub.articleRows, nil
}
func (stub *storeStub) ListEpisodePosts(_ context.Context, _ uuid.UUID, query EpisodePostsQuery) ([]Post, error) {
	stub.episodeQ = query
	return stub.articleRows, nil
}
func (stub *storeStub) UpdatePost(_ context.Context, _ uuid.UUID, _ uuid.UUID, edit PostEdit, _ time.Time) error {
	stub.updated = edit
	return stub.updateErr
}
func (stub *storeStub) DeletePost(_ context.Context, _ uuid.UUID, postID uuid.UUID) error {
	stub.deletedPost = postID
	return stub.updateErr
}
func (stub *storeStub) SetReaction(_ context.Context, _ uuid.UUID, _ uuid.UUID, _ uuid.UUID, kind ReactionKind) error {
	stub.reaction = kind
	return nil
}
func (stub *storeStub) DeleteReaction(context.Context, uuid.UUID, uuid.UUID) error       { return nil }
func (stub *storeStub) AddRepost(context.Context, uuid.UUID, uuid.UUID, uuid.UUID) error { return nil }
func (stub *storeStub) DeleteRepost(context.Context, uuid.UUID, uuid.UUID) error         { return nil }
func (stub *storeStub) AddShare(context.Context, uuid.UUID, uuid.UUID, uuid.UUID) error  { return nil }
func (stub *storeStub) AddView(_ context.Context, _ uuid.UUID, _ uuid.UUID, key string) error {
	stub.viewKey = key
	return nil
}
func (stub *storeStub) DeleteVote(context.Context, uuid.UUID, uuid.UUID, time.Time) error { return nil }
func (stub *storeStub) SetVote(_ context.Context, _ uuid.UUID, _ uuid.UUID, _ uuid.UUID, optionID uuid.UUID, at time.Time) error {
	stub.voteOption = optionID
	stub.voteAt = at
	return nil
}

var fixedNow = time.Date(2026, 11, 12, 9, 0, 0, 0, time.UTC)

func newTestService(store ForumStore) *ForumService {
	service := NewForumService(store)
	service.now = func() time.Time { return fixedNow }
	counter := 0
	service.newID = func() uuid.UUID {
		counter++
		return uuid.NewSHA1(uuid.NameSpaceOID, []byte{byte(counter)})
	}
	return service
}

func TestValidateNewPost(t *testing.T) {
	valid := NewPost{Category: CategorySingleFamily, Body: "  Under contract in Mesa.  "}
	tests := []struct {
		name    string
		mutate  func(NewPost) NewPost
		wantErr error
	}{
		{name: "valid", mutate: func(p NewPost) NewPost { return p }},
		{name: "unknown category", mutate: func(p NewPost) NewPost { p.Category = "castles"; return p }, wantErr: ErrInvalidPost},
		{name: "unknown sentiment", mutate: func(p NewPost) NewPost { p.Sentiment = "sideways"; return p }, wantErr: ErrInvalidPost},
		{name: "empty with nothing attached", mutate: func(p NewPost) NewPost { p.Body = "   "; return p }, wantErr: ErrInvalidPost},
		{name: "poll only", mutate: func(p NewPost) NewPost {
			p.Body = ""
			p.Poll = &NewPoll{Options: []string{"Yes", "No"}}
			return p
		}},
		{name: "too long", mutate: func(p NewPost) NewPost { p.Body = strings.Repeat("a", maxBodyRunes+1); return p }, wantErr: ErrInvalidPost},
		{name: "one poll option", mutate: func(p NewPost) NewPost { p.Poll = &NewPoll{Options: []string{"Yes", " "}}; return p }, wantErr: ErrInvalidPoll},
		{name: "five poll options", mutate: func(p NewPost) NewPost {
			p.Poll = &NewPoll{Options: []string{"a", "b", "c", "d", "e"}}
			return p
		}, wantErr: ErrInvalidPoll},
		{name: "duplicate poll options", mutate: func(p NewPost) NewPost { p.Poll = &NewPoll{Options: []string{"Yes", "yes"}}; return p }, wantErr: ErrInvalidPoll},
		{name: "poll too long", mutate: func(p NewPost) NewPost {
			p.Poll = &NewPoll{Options: []string{"Yes", "No"}, Duration: 8 * 24 * time.Hour}
			return p
		}, wantErr: ErrInvalidPoll},
		{name: "poll and attachment together", mutate: func(p NewPost) NewPost {
			p.Poll = &NewPoll{Options: []string{"Yes", "No"}}
			p.Embed = &Embed{Kind: EmbedProperty, Property: &PropertyEmbed{Price: 1}}
			return p
		}, wantErr: ErrInvalidPost},
		{name: "unknown embed", mutate: func(p NewPost) NewPost { p.Embed = &Embed{Kind: "video"}; return p }, wantErr: ErrInvalidEmbed},
		{name: "property without price", mutate: func(p NewPost) NewPost {
			p.Embed = &Embed{Kind: EmbedProperty, Property: &PropertyEmbed{Specs: "3 bd"}}
			return p
		}, wantErr: ErrInvalidEmbed},
		{name: "property with script image", mutate: func(p NewPost) NewPost {
			p.Embed = &Embed{Kind: EmbedProperty, Property: &PropertyEmbed{Price: 1, Image: "javascript:alert(1)"}}
			return p
		}, wantErr: ErrInvalidEmbed},
		{name: "property with protocol-relative image", mutate: func(p NewPost) NewPost {
			p.Embed = &Embed{Kind: EmbedProperty, Property: &PropertyEmbed{Price: 1, Image: "//evil.test/x.png"}}
			return p
		}, wantErr: ErrInvalidEmbed},
		{name: "valid property", mutate: func(p NewPost) NewPost {
			p.Embed = &Embed{Kind: EmbedProperty, Property: &PropertyEmbed{Price: 412500, Image: "/design/homes/mesa-ranch.svg"}}
			return p
		}},
		{name: "calculation missing rent", mutate: func(p NewPost) NewPost {
			p.Embed = &Embed{Kind: EmbedCalculation, Calculation: &CalculationEmbed{Price: "412500"}}
			return p
		}, wantErr: ErrInvalidEmbed},
		{name: "calculation with letters", mutate: func(p NewPost) NewPost {
			p.Embed = &Embed{Kind: EmbedCalculation, Calculation: &CalculationEmbed{Price: "4e5", Rent: "2450"}}
			return p
		}, wantErr: ErrInvalidEmbed},
		{name: "valid calculation with estimates", mutate: func(p NewPost) NewPost {
			p.Embed = &Embed{Kind: EmbedCalculation, Calculation: &CalculationEmbed{Price: "412500", Down: "25", Rate: "6.75", Rent: "2450"}}
			return p
		}},
		{name: "too many thread posts", mutate: func(p NewPost) NewPost { p.Thread = make([]string, maxThreadPosts+1); return p }, wantErr: ErrInvalidPost},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			_, err := validateNewPost(test.mutate(valid))
			if test.wantErr == nil && err != nil {
				t.Fatalf("unexpected error: %v", err)
			}
			if test.wantErr != nil && !errors.Is(err, test.wantErr) {
				t.Fatalf("error = %v, want %v", err, test.wantErr)
			}
		})
	}
}

func TestValidateNewPostDoesNotMutateInput(t *testing.T) {
	input := NewPost{Category: CategoryLand, Body: "  spaced  ", Poll: &NewPoll{Options: []string{" Yes ", "No"}}}
	cleaned, err := validateNewPost(input)
	if err != nil {
		t.Fatal(err)
	}
	if input.Body != "  spaced  " || input.Poll.Options[0] != " Yes " {
		t.Fatal("validateNewPost changed its input")
	}
	if cleaned.Body != "spaced" || cleaned.Poll.Options[0] != "Yes" || cleaned.Poll.Duration != defaultPollDuration {
		t.Fatalf("cleaned = %+v", cleaned)
	}
}

func TestCreatePostChainsThreadAndPoll(t *testing.T) {
	store := &storeStub{}
	service := newTestService(store)
	actor := uuid.New()

	_, err := service.CreatePost(context.Background(), actor, NewPost{
		Category:  CategoryMultifamily,
		CityLabel: "IND",
		Body:      "Second door.",
		Poll:      &NewPoll{Options: []string{"Yes", "No"}},
		Thread:    []string{"Both sides leased.", "", "Boring on purpose."},
	})
	if err != nil {
		t.Fatal(err)
	}

	if len(store.created) != 3 {
		t.Fatalf("created %d posts, want 3 (empty thread box dropped)", len(store.created))
	}
	first := store.created[0]
	if first.ParentID != nil || first.AuthorID != actor {
		t.Fatalf("first post = %+v", first)
	}
	for index := 1; index < len(store.created); index++ {
		post := store.created[index]
		if post.ParentID == nil || *post.ParentID != store.created[index-1].ID {
			t.Fatalf("thread post %d is not chained to the one before it", index)
		}
		if post.Category != CategoryMultifamily || post.CityLabel != "IND" {
			t.Fatalf("thread post %d did not inherit its forum: %+v", index, post)
		}
		if !post.CreatedAt.After(store.created[index-1].CreatedAt) {
			t.Fatalf("thread post %d is not ordered after the one before it", index)
		}
	}
	if store.poll == nil || store.poll.PostID != first.ID || len(store.poll.Options) != 2 {
		t.Fatalf("poll = %+v", store.poll)
	}
	if !store.poll.EndsAt.Equal(fixedNow.Add(24 * time.Hour)) {
		t.Fatalf("poll ends %v, want 24h after now", store.poll.EndsAt)
	}
}

func TestReplyInheritsParentForum(t *testing.T) {
	parentID := uuid.New()
	store := &storeStub{post: Post{ID: parentID, Category: CategoryFixers, CityLabel: "PHX"}}
	service := newTestService(store)

	if _, err := service.Reply(context.Background(), uuid.New(), parentID, " Keep a year of that gap in the bank. "); err != nil {
		t.Fatal(err)
	}
	reply := store.created[0]
	if reply.ParentID == nil || *reply.ParentID != parentID || reply.Category != CategoryFixers || reply.CityLabel != "PHX" {
		t.Fatalf("reply = %+v", reply)
	}
	if reply.Body != "Keep a year of that gap in the bank." {
		t.Fatalf("reply body was not trimmed: %q", reply.Body)
	}
}

func TestReplyToMissingPost(t *testing.T) {
	service := newTestService(&storeStub{getErr: ErrNotFound})
	_, err := service.Reply(context.Background(), uuid.New(), uuid.New(), "hello")
	if !errors.Is(err, ErrNotFound) {
		t.Fatalf("error = %v, want ErrNotFound", err)
	}
}

func TestEditPostPassesOwnershipErrorThrough(t *testing.T) {
	store := &storeStub{updateErr: ErrForbidden}
	service := newTestService(store)
	_, err := service.EditPost(context.Background(), uuid.New(), uuid.New(), "new words", SentimentUp)
	if !errors.Is(err, ErrForbidden) {
		t.Fatalf("error = %v, want ErrForbidden", err)
	}
	if store.updated.Body != "new words" || store.updated.Sentiment != SentimentUp {
		t.Fatalf("edit = %+v", store.updated)
	}
}

func TestEditPostRejectsEmptyBody(t *testing.T) {
	_, err := newTestService(&storeStub{}).EditPost(context.Background(), uuid.New(), uuid.New(), "  ", SentimentNone)
	if !errors.Is(err, ErrInvalidPost) {
		t.Fatalf("error = %v, want ErrInvalidPost", err)
	}
}

func TestReactRejectsUnknownKind(t *testing.T) {
	store := &storeStub{}
	service := newTestService(store)
	if err := service.React(context.Background(), uuid.New(), uuid.New(), "wow"); !errors.Is(err, ErrInvalidPost) {
		t.Fatalf("error = %v, want ErrInvalidPost", err)
	}
	if err := service.React(context.Background(), uuid.New(), uuid.New(), ReactionBull); err != nil {
		t.Fatal(err)
	}
	if store.reaction != ReactionBull {
		t.Fatalf("reaction = %q", store.reaction)
	}
}

func TestVoteRequiresOptionAndUsesClock(t *testing.T) {
	store := &storeStub{}
	service := newTestService(store)
	if err := service.Vote(context.Background(), uuid.New(), uuid.New(), uuid.Nil); !errors.Is(err, ErrInvalidPoll) {
		t.Fatalf("error = %v, want ErrInvalidPoll", err)
	}
	option := uuid.New()
	if err := service.Vote(context.Background(), uuid.New(), uuid.New(), option); err != nil {
		t.Fatal(err)
	}
	if store.voteOption != option || !store.voteAt.Equal(fixedNow) {
		t.Fatalf("vote = %v at %v", store.voteOption, store.voteAt)
	}
}

func TestSaveProfileNormalisesHandle(t *testing.T) {
	tests := []struct {
		handle  string
		avatar  string
		want    string
		wantErr bool
	}{
		{handle: "@Dana_Flips", want: "dana_flips"},
		{handle: "a", wantErr: true},
		{handle: "has space", wantErr: true},
		{handle: "dana", avatar: "http://insecure.test/a.png", wantErr: true},
		{handle: "dana", avatar: "https://img.clerk.com/a.png", want: "dana"},
	}
	for _, test := range tests {
		t.Run(test.handle, func(t *testing.T) {
			profile, err := newTestService(&storeStub{}).SaveProfile(context.Background(), uuid.New(), ProfileInput{Handle: test.handle, AvatarURL: test.avatar})
			if test.wantErr {
				if !errors.Is(err, ErrInvalidProfile) {
					t.Fatalf("error = %v, want ErrInvalidProfile", err)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if profile.Handle != test.want {
				t.Fatalf("handle = %q, want %q", profile.Handle, test.want)
			}
		})
	}
}

func TestFeedQueryAndLimits(t *testing.T) {
	store := &storeStub{}
	service := newTestService(store)
	if _, err := service.Feed(context.Background(), uuid.Nil, "all", 0); err != nil {
		t.Fatal(err)
	}
	if store.feedQuery.Category != "" || store.feedQuery.Limit != DefaultListLimit {
		t.Fatalf("query = %+v", store.feedQuery)
	}
	if _, err := service.Feed(context.Background(), uuid.Nil, "land", 5000); err != nil {
		t.Fatal(err)
	}
	if store.feedQuery.Category != CategoryLand || store.feedQuery.Limit != MaxListLimit {
		t.Fatalf("query = %+v", store.feedQuery)
	}
	if _, err := service.Feed(context.Background(), uuid.Nil, "castles", 10); !errors.Is(err, ErrInvalidQuery) {
		t.Fatalf("error = %v, want ErrInvalidQuery", err)
	}
	if _, err := service.Replies(context.Background(), uuid.Nil, uuid.New(), -1); err != nil {
		t.Fatal(err)
	}
	if store.replyLimit != DefaultListLimit {
		t.Fatalf("reply limit = %d", store.replyLimit)
	}
}

func TestPublicProfileNormalisesHandleAndNarrowsFeed(t *testing.T) {
	store := &storeStub{profile: Profile{Handle: "dana_doors"}}
	service := newTestService(store)
	profile, _, err := service.PublicProfile(context.Background(), uuid.Nil, " @Dana_Doors ", "", 0)
	if err != nil {
		t.Fatal(err)
	}
	if profile.Handle != "dana_doors" || store.feedQuery.Author != "dana_doors" || store.feedQuery.Limit != DefaultListLimit {
		t.Fatalf("profile = %+v, query = %+v", profile, store.feedQuery)
	}
	for _, bad := range []string{"", "x", "no spaces", "nobody_here"} {
		if _, _, err := service.PublicProfile(context.Background(), uuid.Nil, bad, "", 0); !errors.Is(err, ErrNotFound) {
			t.Fatalf("%q: error = %v, want ErrNotFound", bad, err)
		}
	}
}

func TestPublicProfileReadsTheRequestedTab(t *testing.T) {
	store := &storeStub{profile: Profile{Handle: "dana_doors"}}
	service := newTestService(store)
	for raw, want := range map[string]ProfileTab{"": ProfileTabPosts, "posts": ProfileTabPosts, "replies": ProfileTabReplies, "articles": ProfileTabArticles} {
		if _, _, err := service.PublicProfile(context.Background(), uuid.Nil, "dana_doors", raw, 0); err != nil {
			t.Fatalf("%q: %v", raw, err)
		}
		if store.feedQuery.Tab != want {
			t.Fatalf("%q: tab = %q, want %q", raw, store.feedQuery.Tab, want)
		}
	}
	if _, _, err := service.PublicProfile(context.Background(), uuid.Nil, "dana_doors", "doors", 0); !errors.Is(err, ErrInvalidQuery) {
		t.Fatalf("unknown tab error = %v, want ErrInvalidQuery", err)
	}
}

func TestValidateArticlePostsQuery(t *testing.T) {
	article := uuid.New()
	tests := []struct {
		name       string
		sort       string
		limit      int
		offset     int
		wantSort   ArticleSort
		wantLimit  int
		wantOffset int
		wantErr    error
	}{
		{name: "defaults to top", wantSort: ArticleSortTop, wantLimit: DefaultListLimit},
		{name: "top", sort: "top", limit: 10, wantSort: ArticleSortTop, wantLimit: 10},
		{name: "latest with offset", sort: "latest", limit: 10, offset: 20, wantSort: ArticleSortLatest, wantLimit: 10, wantOffset: 20},
		{name: "limit capped", sort: "latest", limit: 5000, wantSort: ArticleSortLatest, wantLimit: MaxListLimit},
		{name: "unknown sort", sort: "hot", wantErr: ErrInvalidQuery},
		{name: "negative offset", offset: -1, wantErr: ErrInvalidQuery},
		{name: "offset too deep", offset: maxArticleOffset + 1, wantErr: ErrInvalidQuery},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			query, err := validateArticlePostsQuery(article, test.sort, test.limit, test.offset)
			if test.wantErr != nil {
				if !errors.Is(err, test.wantErr) {
					t.Fatalf("error = %v, want %v", err, test.wantErr)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			want := ArticlePostsQuery{ArticleID: article, Sort: test.wantSort, Limit: test.wantLimit, Offset: test.wantOffset}
			if query != want {
				t.Fatalf("query = %+v, want %+v", query, want)
			}
		})
	}
}

func TestArticleRepliesReportsMore(t *testing.T) {
	article := uuid.New()
	rows := []Post{{ID: uuid.New()}, {ID: uuid.New()}, {ID: uuid.New()}}
	tests := []struct {
		name     string
		rows     []Post
		wantLen  int
		wantMore bool
	}{
		{name: "a full page and one more", rows: rows, wantLen: 2, wantMore: true},
		{name: "exactly a page", rows: rows[:2], wantLen: 2},
		{name: "short page", rows: rows[:1], wantLen: 1},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			store := &storeStub{articleRows: test.rows}
			posts, more, err := newTestService(store).ArticleReplies(context.Background(), uuid.Nil, article, "latest", 2, 4)
			if err != nil {
				t.Fatal(err)
			}
			if len(posts) != test.wantLen || more != test.wantMore {
				t.Fatalf("got %d posts, more=%v; want %d, %v", len(posts), more, test.wantLen, test.wantMore)
			}
			// The store is asked for one past the page so "more" needs no count query.
			if store.articleQ != (ArticlePostsQuery{ArticleID: article, Sort: ArticleSortLatest, Limit: 3, Offset: 4}) {
				t.Fatalf("store query = %+v", store.articleQ)
			}
		})
	}
}

func TestReplyToArticleBuildsAnArticlePost(t *testing.T) {
	store := &storeStub{}
	actor, article := uuid.New(), uuid.New()
	if _, err := newTestService(store).ReplyToArticle(context.Background(), actor, article, "  Mesa leases match this.  "); err != nil {
		t.Fatal(err)
	}
	if len(store.created) != 1 {
		t.Fatalf("created %d posts, want 1", len(store.created))
	}
	record := store.created[0]
	if record.ArticleID == nil || *record.ArticleID != article || record.ParentID != nil {
		t.Fatalf("record = %+v, want a top-level take on %s", record, article)
	}
	if record.Category != "" || record.CityLabel != "" || record.Body != "Mesa leases match this." || record.AuthorID != actor {
		t.Fatalf("record = %+v", record)
	}
}

func TestReplyToArticleRejectsEmptyBody(t *testing.T) {
	store := &storeStub{}
	if _, err := newTestService(store).ReplyToArticle(context.Background(), uuid.New(), uuid.New(), "   "); !errors.Is(err, ErrInvalidPost) {
		t.Fatalf("error = %v, want ErrInvalidPost", err)
	}
	if store.created != nil {
		t.Fatal("an empty take reached the store")
	}
}

func TestReplyInheritsParentArticle(t *testing.T) {
	article := uuid.New()
	store := &storeStub{post: Post{ID: uuid.New(), ArticleID: article}}
	if _, err := newTestService(store).Reply(context.Background(), uuid.New(), store.post.ID, "Agreed."); err != nil {
		t.Fatal(err)
	}
	record := store.created[0]
	if record.ArticleID == nil || *record.ArticleID != article || record.Category != "" {
		t.Fatalf("record = %+v, want it to stay on article %s", record, article)
	}
}

type peopleStub struct {
	person Person
	err    error
}

func (stub peopleStub) Person(context.Context, string) (Person, error) { return stub.person, stub.err }

func TestHandleFromEmail(t *testing.T) {
	tests := map[string]string{
		"Jason.Coawette+news@gmail.com": "jason_coawette",
		"dana-doors@example.com":        "dana_doors",
		"a@example.com":                 "member",
		"":                              "member",
		"__x__y__@example.com":          "x_y",
		"élodie@example.com":            "lodie",
		"averyveryveryveryverylongemailname.person@example.com": "averyveryveryveryverylongemail",
	}
	for email, want := range tests {
		if got := HandleFromEmail(email); got != want {
			t.Errorf("HandleFromEmail(%q) = %q, want %q", email, got, want)
		}
		if got := HandleFromEmail(email); !handlePattern.MatchString(got) {
			t.Errorf("HandleFromEmail(%q) = %q, not a valid handle", email, got)
		}
	}
}

func TestProfileAssignsHandleFromEmail(t *testing.T) {
	store := &storeStub{}
	service := newTestService(store).WithPeople(peopleStub{person: Person{
		VerifiedEmails: []string{"jason.coawette@gmail.com"},
		ImageURL:       "https://img.clerk.com/abc",
	}})
	ctx := accounts.WithClerkUserID(context.Background(), "user_123")

	profile, err := service.Profile(ctx, uuid.New())
	if err != nil {
		t.Fatal(err)
	}
	if profile.Handle != "jason_coawette" || profile.AvatarURL != "https://img.clerk.com/abc" {
		t.Fatalf("profile = %+v", profile)
	}
}

func TestProfileAddsSuffixWhenHandleTaken(t *testing.T) {
	store := &storeStub{taken: map[string]bool{"jason": true, "jason_1111": true}}
	service := newTestService(store).WithPeople(peopleStub{person: Person{VerifiedEmails: []string{"jason@x.com"}}})
	suffixes := []string{"1111", "2222"}
	service.digits = func(int) string { next := suffixes[0]; suffixes = suffixes[1:]; return next }
	ctx := accounts.WithClerkUserID(context.Background(), "user_123")

	profile, err := service.Profile(ctx, uuid.New())
	if err != nil {
		t.Fatal(err)
	}
	if profile.Handle != "jason_2222" {
		t.Fatalf("handle = %q, want jason_2222 (tried %v)", profile.Handle, store.tried)
	}
}

func TestProfileWithoutEmailIsMemberWithSuffix(t *testing.T) {
	store := &storeStub{}
	service := newTestService(store).WithPeople(peopleStub{err: errors.New("clerk down")})
	service.digits = func(int) string { return "4821" }
	ctx := accounts.WithClerkUserID(context.Background(), "user_123")

	profile, err := service.Profile(ctx, uuid.New())
	if err != nil {
		t.Fatal(err)
	}
	if profile.Handle != "member_4821" {
		t.Fatalf("handle = %q, want member_4821", profile.Handle)
	}
}

func TestProfileGivesUpWhenEveryHandleTaken(t *testing.T) {
	store := &storeStub{taken: map[string]bool{"jason": true, "jason_0000": true}}
	service := newTestService(store).WithPeople(peopleStub{person: Person{VerifiedEmails: []string{"jason@x.com"}}})
	service.digits = func(int) string { return "0000" }

	_, err := service.Profile(accounts.WithClerkUserID(context.Background(), "u"), uuid.New())
	if !errors.Is(err, ErrHandleTaken) {
		t.Fatalf("err = %v, want ErrHandleTaken", err)
	}
	if len(store.tried) != handleAttempts {
		t.Fatalf("tried %d handles, want %d", len(store.tried), handleAttempts)
	}
}

func TestProfileKeepsExistingProfile(t *testing.T) {
	store := &storeStub{profile: Profile{Handle: "dana_doors"}}
	profile, err := newTestService(store).Profile(context.Background(), uuid.New())
	if err != nil || profile.Handle != "dana_doors" || len(store.tried) != 0 {
		t.Fatalf("profile = %+v, err = %v, tried = %v", profile, err, store.tried)
	}
}

func TestSaveProfileKeepsDetailsTheRequestLeavesOut(t *testing.T) {
	store := &storeStub{profile: Profile{Handle: "dana", DisplayName: "Dana Morales", Bio: "Six doors.", Location: "Mesa, AZ"}}
	newBio := "  Seven   doors now. "
	profile, err := newTestService(store).SaveProfile(context.Background(), uuid.New(), ProfileInput{Handle: "dana", Bio: &newBio})
	if err != nil {
		t.Fatal(err)
	}
	if profile.Bio != "Seven doors now." {
		t.Fatalf("bio = %q", profile.Bio)
	}
	if profile.DisplayName != "Dana Morales" || profile.Location != "Mesa, AZ" {
		t.Fatalf("name, location = %q, %q; want them kept", profile.DisplayName, profile.Location)
	}
}

func TestSaveProfileClearsADetailSentEmpty(t *testing.T) {
	store := &storeStub{profile: Profile{Handle: "dana", Location: "Mesa, AZ"}}
	empty := ""
	profile, err := newTestService(store).SaveProfile(context.Background(), uuid.New(), ProfileInput{Handle: "dana", Location: &empty})
	if err != nil {
		t.Fatal(err)
	}
	if profile.Location != "" {
		t.Fatalf("location = %q, want cleared", profile.Location)
	}
}

func TestSaveProfileRejectsABioOverTheLimit(t *testing.T) {
	long := strings.Repeat("é", MaxBioRunes+1)
	_, err := newTestService(&storeStub{}).SaveProfile(context.Background(), uuid.New(), ProfileInput{Handle: "dana", Bio: &long})
	if !errors.Is(err, ErrInvalidProfile) {
		t.Fatalf("error = %v, want ErrInvalidProfile", err)
	}
}

func TestSaveProfileAcceptsABioAtTheLimitInRunes(t *testing.T) {
	exact := strings.Repeat("é", MaxBioRunes)
	if _, err := newTestService(&storeStub{}).SaveProfile(context.Background(), uuid.New(), ProfileInput{Handle: "dana", Bio: &exact}); err != nil {
		t.Fatal(err)
	}
}

func TestRecordViewStoresHashedToken(t *testing.T) {
	store := &storeStub{}
	service := newTestService(store)
	if err := service.RecordView(context.Background(), uuid.Nil, uuid.New(), "abc"); err != nil {
		t.Fatal(err)
	}
	if len(store.viewKey) != 64 || store.viewKey == "abc" {
		t.Fatalf("view key %q is not a sha256 digest", store.viewKey)
	}
}

func TestRecordViewRejectsEmptyToken(t *testing.T) {
	service := newTestService(&storeStub{})
	if err := service.RecordView(context.Background(), uuid.Nil, uuid.New(), ""); !errors.Is(err, ErrInvalidPost) {
		t.Fatalf("got %v, want ErrInvalidPost", err)
	}
}

var (
	pngBytes  = []byte("\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
	jpegBytes = []byte("\xff\xd8\xff\xe0\x00\x10JFIF")
)

func TestSetBannerStoresDetectedContentType(t *testing.T) {
	for name, image := range map[string][]byte{"image/png": pngBytes, "image/jpeg": jpegBytes} {
		store := &storeStub{}
		if err := newTestService(store).SetBanner(context.Background(), uuid.New(), image); err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		if store.banner.ContentType != name {
			t.Fatalf("stored content type %q, want %q", store.banner.ContentType, name)
		}
	}
}

func TestSetBannerRejectsNonImages(t *testing.T) {
	store := &storeStub{}
	err := newTestService(store).SetBanner(context.Background(), uuid.New(), []byte("<script>alert(1)</script>"))
	if !errors.Is(err, ErrInvalidBanner) || store.banner.ContentType != "" {
		t.Fatalf("got %v, stored %q", err, store.banner.ContentType)
	}
}

func TestSetBannerRejectsOversizedImages(t *testing.T) {
	store := &storeStub{}
	oversized := append(append([]byte{}, pngBytes...), make([]byte, MaxBannerBytes)...)
	if err := newTestService(store).SetBanner(context.Background(), uuid.New(), oversized); !errors.Is(err, ErrInvalidBanner) {
		t.Fatalf("got %v", err)
	}
}

func TestBannerLookupNormalisesHandle(t *testing.T) {
	store := &storeStub{profile: Profile{Handle: "jason"}, banner: Banner{ContentType: "image/png", Image: pngBytes}}
	banner, err := newTestService(store).Banner(context.Background(), " @Jason ")
	if err != nil || banner.ContentType != "image/png" {
		t.Fatalf("got %+v, %v", banner, err)
	}
	if _, err := newTestService(store).Banner(context.Background(), "../etc"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("got %v", err)
	}
}

func TestEpisodeRepliesReportsMore(t *testing.T) {
	rows := []Post{{ID: uuid.New()}, {ID: uuid.New()}, {ID: uuid.New()}}
	tests := []struct {
		name     string
		rows     []Post
		wantLen  int
		wantMore bool
	}{
		{name: "a full page and one more", rows: rows, wantLen: 2, wantMore: true},
		{name: "exactly a page", rows: rows[:2], wantLen: 2},
		{name: "short page", rows: rows[:1], wantLen: 1},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			store := &storeStub{articleRows: test.rows}
			posts, more, err := newTestService(store).EpisodeReplies(context.Background(), uuid.Nil, "abc123", "latest", 2, 4)
			if err != nil {
				t.Fatal(err)
			}
			if len(posts) != test.wantLen || more != test.wantMore {
				t.Fatalf("got %d posts, more=%v; want %d, %v", len(posts), more, test.wantLen, test.wantMore)
			}
			if store.episodeQ != (EpisodePostsQuery{EpisodeID: "abc123", Sort: ArticleSortLatest, Limit: 3, Offset: 4}) {
				t.Fatalf("store query = %+v", store.episodeQ)
			}
		})
	}
}

func TestEpisodeRepliesRejectsBadQueries(t *testing.T) {
	service := newTestService(&storeStub{})
	for name, call := range map[string]func() error{
		"unknown sort": func() error {
			_, _, err := service.EpisodeReplies(context.Background(), uuid.Nil, "abc", "hot", 5, 0)
			return err
		},
		"negative": func() error {
			_, _, err := service.EpisodeReplies(context.Background(), uuid.Nil, "abc", "top", 5, -1)
			return err
		},
		"too deep": func() error {
			_, _, err := service.EpisodeReplies(context.Background(), uuid.Nil, "abc", "top", 5, maxArticleOffset+1)
			return err
		},
	} {
		if err := call(); !errors.Is(err, ErrInvalidQuery) {
			t.Fatalf("%s: error = %v, want ErrInvalidQuery", name, err)
		}
	}
}

func TestEpisodeIDsMustBeSafeShortText(t *testing.T) {
	service := newTestService(&storeStub{})
	for name, id := range map[string]string{
		"empty":      "",
		"spaces":     "   ",
		"too long":   strings.Repeat("a", maxEpisodeIDLength+1),
		"newline":    "abc\ndef",
		"whitespace": "abc def",
	} {
		if _, _, err := service.EpisodeReplies(context.Background(), uuid.Nil, id, "top", 5, 0); !errors.Is(err, ErrNotFound) {
			t.Fatalf("read %s: error = %v, want ErrNotFound", name, err)
		}
		if _, err := service.ReplyToEpisode(context.Background(), uuid.New(), id, "hello"); !errors.Is(err, ErrNotFound) {
			t.Fatalf("write %s: error = %v, want ErrNotFound", name, err)
		}
	}
}

func TestReplyToEpisodeBuildsAnEpisodePost(t *testing.T) {
	store := &storeStub{}
	actor := uuid.New()
	if _, err := newTestService(store).ReplyToEpisode(context.Background(), actor, "dQw4w9WgXcQ", "  Great episode.  "); err != nil {
		t.Fatal(err)
	}
	record := store.created[0]
	if record.EpisodeID == nil || *record.EpisodeID != "dQw4w9WgXcQ" || record.ParentID != nil || record.ArticleID != nil {
		t.Fatalf("record = %+v, want a top-level comment on the episode", record)
	}
	if record.Category != "" || record.CityLabel != "" || record.Body != "Great episode." || record.AuthorID != actor {
		t.Fatalf("record = %+v", record)
	}
}

func TestReplyToEpisodeRejectsEmptyBody(t *testing.T) {
	store := &storeStub{}
	if _, err := newTestService(store).ReplyToEpisode(context.Background(), uuid.New(), "abc", "   "); !errors.Is(err, ErrInvalidPost) {
		t.Fatalf("error = %v, want ErrInvalidPost", err)
	}
	if store.created != nil {
		t.Fatal("an empty comment reached the store")
	}
}

func TestReplyInheritsParentEpisode(t *testing.T) {
	store := &storeStub{post: Post{ID: uuid.New(), EpisodeID: "dQw4w9WgXcQ"}}
	if _, err := newTestService(store).Reply(context.Background(), uuid.New(), store.post.ID, "Agreed."); err != nil {
		t.Fatal(err)
	}
	record := store.created[0]
	if record.EpisodeID == nil || *record.EpisodeID != "dQw4w9WgXcQ" || record.Category != "" {
		t.Fatalf("record = %+v, want it to stay on the episode", record)
	}
}
