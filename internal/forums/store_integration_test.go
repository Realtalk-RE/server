package forums

import (
	"context"
	"errors"
	"os"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

func integrationPool(t *testing.T) (*pgxpool.Pool, context.Context) {
	t.Helper()
	databaseURL := os.Getenv("TEST_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("set TEST_DATABASE_URL through go run ./cmd/dev test")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	t.Cleanup(cancel)
	pool, err := pgxpool.New(ctx, databaseURL)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	return pool, ctx
}

// newMember provisions an account the way the auth middleware does and,
// when handle is non-empty, gives it a forum profile.
func newMember(t *testing.T, ctx context.Context, pool *pgxpool.Pool, service *ForumService, handle string) uuid.UUID {
	t.Helper()
	accountService := accounts.NewAccountService(accounts.NewPostgresAccountStore(pool))
	id, err := accountService.EnsureAccount(ctx, "clerk-"+uuid.NewString())
	if err != nil {
		t.Fatal(err)
	}
	if handle != "" {
		if _, err := service.SaveProfile(ctx, id, ProfileInput{Handle: handle}); err != nil {
			t.Fatal(err)
		}
	}
	return id
}

func uniqueHandle(prefix string) string {
	return prefix + "_" + uuid.NewString()[:8]
}

func TestForumStoreEndToEnd(t *testing.T) {
	pool, ctx := integrationPool(t)
	store := NewPostgresForumStore(pool)
	service := NewForumService(store)

	author := newMember(t, ctx, pool, service, uniqueHandle("author"))
	other := newMember(t, ctx, pool, service, uniqueHandle("other"))
	noProfile := newMember(t, ctx, pool, service, "")

	// Handles are unique by constraint.
	authorProfile, err := service.Profile(ctx, author)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := service.SaveProfile(ctx, other, ProfileInput{Handle: authorProfile.Handle}); !errors.Is(err, ErrHandleTaken) {
		t.Fatalf("taking another member's handle: %v, want ErrHandleTaken", err)
	}

	// A member without a handle can't post yet.
	if _, err := service.CreatePost(ctx, noProfile, NewPost{Category: CategoryLand, Body: "hi"}); !errors.Is(err, ErrProfileMissing) {
		t.Fatalf("posting without a profile: %v, want ErrProfileMissing", err)
	}

	calculation := &Embed{Kind: EmbedCalculation, Calculation: &CalculationEmbed{Price: "412500", Down: "25", Rate: "6.75", Rent: "2450"}}
	if _, err := service.CreatePost(ctx, author, NewPost{
		Category: CategorySingleFamily,
		Body:     "Both at once.",
		Embed:    calculation,
		Poll:     &NewPoll{Options: []string{"Yes", "No"}},
	}); !errors.Is(err, ErrInvalidPost) {
		t.Fatalf("posting a poll with an attachment: %v, want ErrInvalidPost", err)
	}
	attached, err := service.CreatePost(ctx, author, NewPost{Category: CategoryLand, Body: "Real numbers.", Embed: calculation})
	if err != nil {
		t.Fatal(err)
	}
	if attached.Embed == nil || attached.Embed.Calculation.Rent != "2450" {
		t.Fatalf("attached post = %+v", attached)
	}

	post, err := service.CreatePost(ctx, author, NewPost{
		Category:  CategorySingleFamily,
		CityLabel: "PHX",
		Sentiment: SentimentUp,
		Body:      "Under contract in Mesa.",
		Poll:      &NewPoll{Options: []string{"Yes", "No"}},
		Thread:    []string{"Seller cut $12.5k.", "Real numbers below."},
	})
	if err != nil {
		t.Fatal(err)
	}
	if post.Poll == nil || len(post.Poll.Options) != 2 {
		t.Fatalf("created post = %+v", post)
	}
	if post.Replies != 1 {
		t.Fatalf("root has %d direct replies, want 1 (the thread is a chain)", post.Replies)
	}

	// Nobody can edit or delete someone else's post.
	if _, err := service.EditPost(ctx, other, post.ID, "hijacked", SentimentDown); !errors.Is(err, ErrForbidden) {
		t.Fatalf("editing another member's post: %v, want ErrForbidden", err)
	}
	if err := service.DeletePost(ctx, other, post.ID); !errors.Is(err, ErrForbidden) {
		t.Fatalf("deleting another member's post: %v, want ErrForbidden", err)
	}
	// Row-level security refuses it too, even with the Go check bypassed.
	if err := db.WithUserTx(ctx, pool, other.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `UPDATE app.posts SET body = 'hijacked' WHERE id = $1`, post.ID)
		if err != nil {
			return err
		}
		if tag.RowsAffected() != 0 {
			t.Fatal("row-level security let another account update the post")
		}
		tag, err = tx.Exec(ctx, `DELETE FROM app.posts WHERE id = $1`, post.ID)
		if err != nil {
			return err
		}
		if tag.RowsAffected() != 0 {
			t.Fatal("row-level security let another account delete the post")
		}
		return nil
	}); err != nil {
		t.Fatal(err)
	}

	// The author can edit their own post.
	edited, err := service.EditPost(ctx, author, post.ID, "Under contract in Mesa. Updated.", SentimentNone)
	if err != nil {
		t.Fatal(err)
	}
	if edited.Body != "Under contract in Mesa. Updated." || edited.Sentiment != SentimentNone {
		t.Fatalf("edited = %+v", edited)
	}

	// Reactions: one per member, changeable, removable.
	if err := service.React(ctx, other, post.ID, ReactionLike); err != nil {
		t.Fatal(err)
	}
	if err := service.React(ctx, other, post.ID, ReactionBull); err != nil {
		t.Fatal(err)
	}
	if err := service.React(ctx, author, post.ID, ReactionLike); err != nil {
		t.Fatal(err)
	}
	seen, err := service.Post(ctx, other, post.ID)
	if err != nil {
		t.Fatal(err)
	}
	if seen.Reactions != (ReactionCounts{Like: 1, Bull: 1}) || seen.MyReaction != ReactionBull {
		t.Fatalf("reactions = %+v mine = %q", seen.Reactions, seen.MyReaction)
	}
	if err := service.React(ctx, other, uuid.New(), ReactionLike); !errors.Is(err, ErrNotFound) {
		t.Fatalf("reacting to a missing post: %v, want ErrNotFound", err)
	}
	// One member can't remove another's reaction.
	if err := db.WithUserTx(ctx, pool, other.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM app.reactions WHERE post_id = $1 AND account_id = $2`, post.ID, author)
		if err == nil && tag.RowsAffected() != 0 {
			t.Fatal("row-level security let another account delete a reaction")
		}
		return err
	}); err != nil {
		t.Fatal(err)
	}
	if err := service.Unreact(ctx, other, post.ID); err != nil {
		t.Fatal(err)
	}

	// Reposts and shares count once per member.
	for range 2 {
		if err := service.Repost(ctx, other, post.ID); err != nil {
			t.Fatal(err)
		}
		if err := service.Share(ctx, other, post.ID); err != nil {
			t.Fatal(err)
		}
	}
	seen, err = service.Post(ctx, other, post.ID)
	if err != nil {
		t.Fatal(err)
	}
	if seen.Reposts != 1 || !seen.Reposted || seen.Shares != 1 || seen.MyReaction != "" || seen.Reactions.Like != 1 {
		t.Fatalf("after interactions = %+v", seen)
	}

	// Votes: change, reject a foreign option, refuse once closed.
	if err := service.Vote(ctx, other, post.Poll.ID, post.Poll.Options[0].ID); err != nil {
		t.Fatal(err)
	}
	if err := service.Vote(ctx, other, post.Poll.ID, post.Poll.Options[1].ID); err != nil {
		t.Fatal(err)
	}
	if err := service.Vote(ctx, other, post.Poll.ID, uuid.New()); !errors.Is(err, ErrInvalidPoll) {
		t.Fatalf("voting for a foreign option: %v, want ErrInvalidPoll", err)
	}
	seen, err = service.Post(ctx, other, post.ID)
	if err != nil {
		t.Fatal(err)
	}
	if seen.Poll.MyVote != post.Poll.Options[1].ID || seen.Poll.Options[0].Votes != 0 || seen.Poll.Options[1].Votes != 1 {
		t.Fatalf("poll = %+v", seen.Poll)
	}
	if err := store.SetVote(ctx, other, uuid.New(), post.Poll.ID, post.Poll.Options[0].ID, post.Poll.EndsAt.Add(time.Second)); !errors.Is(err, ErrPollClosed) {
		t.Fatalf("voting after the poll ended: %v, want ErrPollClosed", err)
	}

	// Replies, and the public (signed-out) feed.
	reply, err := service.Reply(ctx, other, post.ID, "Respect for posting the numbers.")
	if err != nil {
		t.Fatal(err)
	}
	replies, err := service.Replies(ctx, uuid.Nil, post.ID, 10)
	if err != nil {
		t.Fatal(err)
	}
	if len(replies) != 2 || replies[0].Body != "Seller cut $12.5k." || replies[1].ID != reply.ID {
		t.Fatalf("replies = %+v", replies)
	}
	if err := service.DeletePost(ctx, other, reply.ID); err != nil {
		t.Fatalf("deleting your own reply: %v", err)
	}
	feed, err := service.Feed(ctx, uuid.Nil, string(CategorySingleFamily), 100)
	if err != nil {
		t.Fatal(err)
	}
	found := false
	for _, item := range feed {
		if item.ParentID != uuid.Nil {
			t.Fatal("feed returned a reply")
		}
		if item.ID == post.ID {
			found = true
			if item.Reposted || item.MyReaction != "" {
				t.Fatal("signed-out feed showed a viewer's own state")
			}
		}
	}
	if !found {
		t.Fatal("new post missing from the feed")
	}

	// Deleting the root takes its thread, reactions and poll with it.
	if err := service.DeletePost(ctx, author, post.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := service.Post(ctx, author, post.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("deleted post: %v, want ErrNotFound", err)
	}
	var leftovers int
	if err := pool.QueryRow(ctx, `SELECT
		(SELECT count(*) FROM app.posts WHERE parent_id = $1) +
		(SELECT count(*) FROM app.reactions WHERE post_id = $1) +
		(SELECT count(*) FROM app.polls WHERE post_id = $1)`, post.ID).Scan(&leftovers); err != nil {
		t.Fatal(err)
	}
	if leftovers != 0 {
		t.Fatalf("%d rows outlived their deleted post", leftovers)
	}
}

// insertArticle adds a story the way cmd/articles-worker does, with the
// given review status.
func insertArticle(t *testing.T, ctx context.Context, pool *pgxpool.Pool, status string) uuid.UUID {
	t.Helper()
	id := uuid.New()
	if _, err := pool.Exec(
		ctx,
		`INSERT INTO app.articles (id, source_url, source_outlet, topic, headline, dek, status, published_at)
		 VALUES ($1, $2, 'Test Wire', 'Market', 'Phoenix rents rise', 'A fourth month.', $3, now())`,
		id, "https://example.test/"+id.String(), status,
	); err != nil {
		t.Fatal(err)
	}
	return id
}

func TestArticleRepliesEndToEnd(t *testing.T) {
	pool, ctx := integrationPool(t)
	service := NewForumService(NewPostgresForumStore(pool))
	author := newMember(t, ctx, pool, service, uniqueHandle("taker"))
	fan := newMember(t, ctx, pool, service, uniqueHandle("fan"))
	published := insertArticle(t, ctx, pool, "published")
	pending := insertArticle(t, ctx, pool, "pending_review")

	// A take on a story that isn't published is refused - by the policy,
	// since the service never reads the article itself.
	if _, err := service.ReplyToArticle(ctx, author, pending, "Too early."); !errors.Is(err, ErrNotFound) {
		t.Fatalf("take on a pending article: %v, want ErrNotFound", err)
	}
	if _, err := service.ReplyToArticle(ctx, author, uuid.New(), "Nowhere."); !errors.Is(err, ErrNotFound) {
		t.Fatalf("take on a missing article: %v, want ErrNotFound", err)
	}

	older, err := service.ReplyToArticle(ctx, author, published, "Mesa leases match this.")
	if err != nil {
		t.Fatal(err)
	}
	newer, err := service.ReplyToArticle(ctx, fan, published, "Watch the permits.")
	if err != nil {
		t.Fatal(err)
	}
	if older.ArticleID != published || older.Category != "" {
		t.Fatalf("take = %+v", older)
	}

	// The older take draws engagement, so Top leads with it and Latest
	// with the newer one. A reply stays on the article and isn't a take.
	if err := service.React(ctx, fan, older.ID, ReactionLike); err != nil {
		t.Fatal(err)
	}
	reply, err := service.Reply(ctx, fan, older.ID, "Same in Tempe.")
	if err != nil {
		t.Fatal(err)
	}
	if reply.ArticleID != published {
		t.Fatalf("reply article = %s, want %s", reply.ArticleID, published)
	}

	top, more, err := service.ArticleReplies(ctx, uuid.Nil, published, "top", 10, 0)
	if err != nil {
		t.Fatal(err)
	}
	if more || len(top) != 2 || top[0].ID != older.ID || top[0].Replies != 1 || top[0].Reactions.Like != 1 {
		t.Fatalf("top = %+v, more = %v", top, more)
	}
	latest, more, err := service.ArticleReplies(ctx, uuid.Nil, published, "latest", 1, 0)
	if err != nil {
		t.Fatal(err)
	}
	if !more || len(latest) != 1 || latest[0].ID != newer.ID {
		t.Fatalf("latest page 1 = %+v, more = %v", latest, more)
	}
	latest, more, err = service.ArticleReplies(ctx, uuid.Nil, published, "latest", 1, 1)
	if err != nil {
		t.Fatal(err)
	}
	if more || len(latest) != 1 || latest[0].ID != older.ID {
		t.Fatalf("latest page 2 = %+v, more = %v", latest, more)
	}

	// Takes stay out of the forum feed and off the profile post count.
	feed, err := service.Feed(ctx, uuid.Nil, "", MaxListLimit)
	if err != nil {
		t.Fatal(err)
	}
	for _, post := range feed {
		if post.ArticleID != uuid.Nil {
			t.Fatalf("article take %s leaked into the forum feed", post.ID)
		}
	}
	profile, _, err := service.PublicProfile(ctx, uuid.Nil, mustHandle(t, ctx, service, author), "", 10)
	if err != nil {
		t.Fatal(err)
	}
	if profile.Posts != 0 {
		t.Fatalf("profile counts %d posts, want 0 (takes aren't forum posts)", profile.Posts)
	}

	// The database refuses a post that is both on an article and in a forum.
	err = db.WithUserTx(ctx, pool, author.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.posts (id, author_id, article_id, category, body) VALUES ($1, $2, $3, 'land', 'both')`,
			uuid.New(), author, published,
		)
		return err
	})
	if err == nil {
		t.Fatal("a post with both an article and a category was accepted")
	}
}

func mustHandle(t *testing.T, ctx context.Context, service *ForumService, account uuid.UUID) string {
	t.Helper()
	profile, err := service.Profile(ctx, account)
	if err != nil {
		t.Fatal(err)
	}
	return profile.Handle
}

type fixedPeople struct{ email string }

func (people fixedPeople) Person(context.Context, string) (Person, error) {
	return Person{VerifiedEmails: []string{people.email}}, nil
}

// TestProfileAssignsUniqueHandle covers ENG-708 against real Postgres: a
// member's first Profile call claims a handle from their email, a second
// member with the same email local part gets a suffixed one, and calling
// Profile again never changes a handle already assigned.
func TestProfileAssignsUniqueHandle(t *testing.T) {
	pool, ctx := integrationPool(t)
	local := uniqueHandle("eng708")
	service := NewForumService(NewPostgresForumStore(pool)).WithPeople(fixedPeople{email: local + "@example.com"})
	ctx = accounts.WithClerkUserID(ctx, "user_test")

	first := newMember(t, ctx, pool, service, "")
	second := newMember(t, ctx, pool, service, "")

	firstProfile, err := service.Profile(ctx, first)
	if err != nil {
		t.Fatal(err)
	}
	if firstProfile.Handle != local {
		t.Fatalf("first handle = %q, want %q", firstProfile.Handle, local)
	}
	secondProfile, err := service.Profile(ctx, second)
	if err != nil {
		t.Fatal(err)
	}
	if secondProfile.Handle == local || !handlePattern.MatchString(secondProfile.Handle) {
		t.Fatalf("second handle = %q, want a unique suffixed handle", secondProfile.Handle)
	}
	again, err := service.Profile(ctx, first)
	if err != nil || again.Handle != firstProfile.Handle {
		t.Fatalf("second call = %+v, %v; want the same handle", again, err)
	}

	// The member can rename it, and CreateProfile never overwrites it.
	if _, err := service.SaveProfile(ctx, first, ProfileInput{Handle: local + "_x"}); err != nil {
		t.Fatal(err)
	}
	if err := service.store.CreateProfile(ctx, Profile{AccountID: first, Handle: uniqueHandle("nope")}); err != nil {
		t.Fatal(err)
	}
	if renamed, _ := service.Profile(ctx, first); renamed.Handle != local+"_x" {
		t.Fatalf("handle after CreateProfile = %q, want %q", renamed.Handle, local+"_x")
	}
}

func TestProfileBannerEndToEnd(t *testing.T) {
	pool, ctx := integrationPool(t)
	store := NewPostgresForumStore(pool)
	service := NewForumService(store)

	owner := newMember(t, ctx, pool, service, uniqueHandle("banner"))
	stranger := newMember(t, ctx, pool, service, uniqueHandle("stranger"))
	noProfile := newMember(t, ctx, pool, service, "")
	profile, err := service.Profile(ctx, owner)
	if err != nil {
		t.Fatal(err)
	}
	if profile.BannerVersion != 0 {
		t.Fatalf("new profile has banner version %d", profile.BannerVersion)
	}

	if err := service.SetBanner(ctx, noProfile, pngBytes); !errors.Is(err, ErrProfileMissing) {
		t.Fatalf("banner without a profile: %v, want ErrProfileMissing", err)
	}
	if err := service.SetBanner(ctx, owner, pngBytes); err != nil {
		t.Fatal(err)
	}
	banner, err := service.Banner(ctx, profile.Handle)
	if err != nil || banner.ContentType != "image/png" {
		t.Fatalf("banner %+v, %v", banner, err)
	}
	if updated, _ := service.Profile(ctx, owner); updated.BannerVersion == 0 {
		t.Fatal("profile does not report the banner")
	}

	if err := service.RemoveBanner(ctx, stranger); err != nil {
		t.Fatal(err)
	}
	if _, err := service.Banner(ctx, profile.Handle); err != nil {
		t.Fatalf("a stranger removed someone else's banner: %v", err)
	}
	if err := service.RemoveBanner(ctx, owner); err != nil {
		t.Fatal(err)
	}
	if _, err := service.Banner(ctx, profile.Handle); !errors.Is(err, ErrNotFound) {
		t.Fatalf("after removal: %v, want ErrNotFound", err)
	}
}

func TestEpisodeRepliesEndToEnd(t *testing.T) {
	pool, ctx := integrationPool(t)
	service := NewForumService(NewPostgresForumStore(pool))
	author := newMember(t, ctx, pool, service, uniqueHandle("listener"))
	fan := newMember(t, ctx, pool, service, uniqueHandle("fan"))
	episode := "ep-" + uuid.NewString()

	older, err := service.ReplyToEpisode(ctx, author, episode, "Great episode.")
	if err != nil {
		t.Fatal(err)
	}
	newer, err := service.ReplyToEpisode(ctx, fan, episode, "The rent segment was useful.")
	if err != nil {
		t.Fatal(err)
	}
	if older.EpisodeID != episode || older.Category != "" || older.ArticleID != uuid.Nil {
		t.Fatalf("comment = %+v", older)
	}

	if err := service.React(ctx, fan, older.ID, ReactionLike); err != nil {
		t.Fatal(err)
	}
	reply, err := service.Reply(ctx, fan, older.ID, "Agreed.")
	if err != nil {
		t.Fatal(err)
	}
	if reply.EpisodeID != episode {
		t.Fatalf("reply episode = %q, want %q", reply.EpisodeID, episode)
	}

	top, more, err := service.EpisodeReplies(ctx, uuid.Nil, episode, "top", 10, 0)
	if err != nil {
		t.Fatal(err)
	}
	if more || len(top) != 2 || top[0].ID != older.ID || top[0].Replies != 1 || top[0].Reactions.Like != 1 {
		t.Fatalf("top = %+v, more = %v", top, more)
	}
	latest, more, err := service.EpisodeReplies(ctx, uuid.Nil, episode, "latest", 1, 0)
	if err != nil {
		t.Fatal(err)
	}
	if !more || len(latest) != 1 || latest[0].ID != newer.ID {
		t.Fatalf("latest page 1 = %+v, more = %v", latest, more)
	}

	other, _, err := service.EpisodeReplies(ctx, uuid.Nil, "ep-"+uuid.NewString(), "top", 10, 0)
	if err != nil {
		t.Fatal(err)
	}
	if len(other) != 0 {
		t.Fatalf("another episode shows %d comments, want 0", len(other))
	}

	feed, err := service.Feed(ctx, uuid.Nil, "", MaxListLimit)
	if err != nil {
		t.Fatal(err)
	}
	for _, post := range feed {
		if post.EpisodeID != "" {
			t.Fatalf("episode comment %s leaked into the forum feed", post.ID)
		}
	}
	profile, _, err := service.PublicProfile(ctx, uuid.Nil, mustHandle(t, ctx, service, author), "", 10)
	if err != nil {
		t.Fatal(err)
	}
	if profile.Posts != 0 {
		t.Fatalf("profile counts %d posts, want 0", profile.Posts)
	}

	err = db.WithUserTx(ctx, pool, author.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.posts (id, author_id, episode_id, category, body) VALUES ($1, $2, $3, 'land', 'both homes')`,
			uuid.New(), author, episode,
		)
		return err
	})
	if err == nil {
		t.Fatal("a post in a forum and on an episode was accepted")
	}
}
