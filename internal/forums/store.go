package forums

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/jackc/pgx/v5/pgxpool"
)

// PostgreSQL error codes translated at this boundary.
const (
	pgUniqueViolation     = "23505"
	pgForeignKeyViolation = "23503"
	// pgRLSViolation is "new row violates row-level security policy": the
	// posts_insert policy refusing a take on an article that isn't published.
	pgRLSViolation = "42501"
)

// PostgresForumStore persists forum content in the app.profiles, posts,
// reactions, reposts, shares and poll tables.
type PostgresForumStore struct{ DB *pgxpool.Pool }

// NewPostgresForumStore returns a forum store backed by pool.
func NewPostgresForumStore(pool *pgxpool.Pool) *PostgresForumStore {
	return &PostgresForumStore{DB: pool}
}

// postColumns selects a post as a viewer sees it. $1 is the viewer's
// account ID, or NULL for a signed-out visitor; every count is a lateral
// aggregate so one query returns the whole page, never one query per post.
const postColumns = `
	SELECT p.id, p.author_id, p.parent_id, p.article_id, p.episode_id, pr.handle, pr.avatar_url,
	       p.category, p.city_label, p.sentiment, p.body, p.embed,
	       p.created_at, p.updated_at,
	       rc.likes, rc.bulls, rc.bears, COALESCE(rc.mine, ''),
	       (SELECT count(*) FROM app.posts c WHERE c.parent_id = p.id),
	       rp.total, COALESCE(rp.mine, false),
	       (SELECT count(*) FROM app.shares s WHERE s.post_id = p.id),
	       (SELECT count(*) FROM app.post_views v WHERE v.post_id = p.id)
	FROM app.posts p
	JOIN app.profiles pr ON pr.id = p.author_id
	CROSS JOIN LATERAL (
	    SELECT count(*) FILTER (WHERE r.kind = 'like') AS likes,
	           count(*) FILTER (WHERE r.kind = 'bull') AS bulls,
	           count(*) FILTER (WHERE r.kind = 'bear') AS bears,
	           max(r.kind) FILTER (WHERE r.account_id = $1::uuid) AS mine
	    FROM app.reactions r WHERE r.post_id = p.id
	) rc
	CROSS JOIN LATERAL (
	    SELECT count(*) AS total, bool_or(x.account_id = $1::uuid) AS mine
	    FROM app.reposts x WHERE x.post_id = p.id
	) rp`

func (store *PostgresForumStore) GetProfile(ctx context.Context, accountID uuid.UUID) (Profile, error) {
	profile := Profile{AccountID: accountID}
	err := db.WithUserTx(ctx, store.DB, accountID.String(), func(tx pgx.Tx) error {
		return tx.QueryRow(
			ctx,
			`SELECT handle, avatar_url, display_name, bio, location,
			        COALESCE((SELECT extract(epoch FROM b.updated_at)::bigint FROM app.profile_banners b WHERE b.profile_id = app.profiles.id), 0)
			 FROM app.profiles WHERE id = $1`,
			accountID,
		).Scan(&profile.Handle, &profile.AvatarURL, &profile.DisplayName, &profile.Bio, &profile.Location, &profile.BannerVersion)
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return Profile{}, ErrNotFound
	}
	if err != nil {
		return Profile{}, fmt.Errorf("get profile: %w", err)
	}
	return profile, nil
}

func (store *PostgresForumStore) GetPublicProfile(ctx context.Context, handle string) (PublicProfile, error) {
	var profile PublicProfile
	err := store.withViewerTx(ctx, uuid.Nil, func(tx pgx.Tx) error {
		return tx.QueryRow(
			ctx,
			`SELECT pr.handle, pr.avatar_url, pr.display_name, pr.bio, pr.location, pr.created_at,
			        (SELECT count(*) FROM app.posts p WHERE p.author_id = pr.id AND p.parent_id IS NULL AND p.article_id IS NULL AND p.episode_id IS NULL),
			        COALESCE((SELECT extract(epoch FROM b.updated_at)::bigint FROM app.profile_banners b WHERE b.profile_id = pr.id), 0)
			 FROM app.profiles pr WHERE pr.handle = $1`,
			handle,
		).Scan(&profile.Handle, &profile.AvatarURL, &profile.DisplayName, &profile.Bio, &profile.Location, &profile.JoinedAt, &profile.Posts, &profile.BannerVersion)
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return PublicProfile{}, ErrNotFound
	}
	if err != nil {
		return PublicProfile{}, fmt.Errorf("get public profile: %w", err)
	}
	return profile, nil
}

func (store *PostgresForumStore) SetBanner(ctx context.Context, actor uuid.UUID, banner Banner) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(
			ctx,
			`INSERT INTO app.profile_banners (profile_id, content_type, image, updated_at)
			 SELECT id, $2, $3, now() FROM app.profiles WHERE id = $1
			 ON CONFLICT (profile_id) DO UPDATE
			 SET content_type = EXCLUDED.content_type, image = EXCLUDED.image, updated_at = now()`,
			actor,
			banner.ContentType,
			banner.Image,
		)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrProfileMissing
		}
		return nil
	})
	if errors.Is(err, ErrProfileMissing) {
		return err
	}
	if err != nil {
		return fmt.Errorf("set banner: %w", err)
	}
	return nil
}

func (store *PostgresForumStore) DeleteBanner(ctx context.Context, actor uuid.UUID) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM app.profile_banners WHERE profile_id = $1`, actor)
		return err
	})
	if err != nil {
		return fmt.Errorf("delete banner: %w", err)
	}
	return nil
}

func (store *PostgresForumStore) GetBanner(ctx context.Context, handle string) (Banner, error) {
	var banner Banner
	err := store.withViewerTx(ctx, uuid.Nil, func(tx pgx.Tx) error {
		return tx.QueryRow(
			ctx,
			`SELECT b.content_type, b.image, b.updated_at
			 FROM app.profile_banners b JOIN app.profiles pr ON pr.id = b.profile_id
			 WHERE pr.handle = $1`,
			handle,
		).Scan(&banner.ContentType, &banner.Image, &banner.UpdatedAt)
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return Banner{}, ErrNotFound
	}
	if err != nil {
		return Banner{}, fmt.Errorf("get banner: %w", err)
	}
	return banner, nil
}

func (store *PostgresForumStore) UpsertProfile(ctx context.Context, profile Profile) error {
	err := db.WithUserTx(ctx, store.DB, profile.AccountID.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.profiles (id, handle, avatar_url, display_name, bio, location) VALUES ($1, $2, $3, $4, $5, $6)
			 ON CONFLICT (id) DO UPDATE
			 SET handle = EXCLUDED.handle, avatar_url = EXCLUDED.avatar_url,
			     display_name = EXCLUDED.display_name, bio = EXCLUDED.bio, location = EXCLUDED.location,
			     updated_at = now()`,
			profile.AccountID,
			profile.Handle,
			profile.AvatarURL,
			profile.DisplayName,
			profile.Bio,
			profile.Location,
		)
		return err
	})
	if isPgError(err, pgUniqueViolation) {
		return ErrHandleTaken
	}
	if err != nil {
		return fmt.Errorf("upsert profile: %w", err)
	}
	return nil
}

// CreateProfile inserts profile unless profile.AccountID already has one, so
// two concurrent first visits can't overwrite each other's handle. A handle
// another account holds returns ErrHandleTaken.
func (store *PostgresForumStore) CreateProfile(ctx context.Context, profile Profile) error {
	err := db.WithUserTx(ctx, store.DB, profile.AccountID.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.profiles (id, handle, avatar_url) VALUES ($1, $2, $3)
			 ON CONFLICT (id) DO NOTHING`,
			profile.AccountID,
			profile.Handle,
			profile.AvatarURL,
		)
		return err
	})
	if isPgError(err, pgUniqueViolation) {
		return ErrHandleTaken
	}
	if err != nil {
		return fmt.Errorf("create profile: %w", err)
	}
	return nil
}

// CreatePosts inserts posts (a post and its thread, or one reply) and the
// optional poll in one transaction. The actor must have a profile; a
// missing parent returns ErrNotFound.
func (store *PostgresForumStore) CreatePosts(ctx context.Context, actor uuid.UUID, posts []PostRecord, poll *PollRecord) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		var hasProfile bool
		if err := tx.QueryRow(ctx, `SELECT EXISTS(SELECT 1 FROM app.profiles WHERE id = $1)`, actor).Scan(&hasProfile); err != nil {
			return err
		}
		if !hasProfile {
			return ErrProfileMissing
		}
		for _, post := range posts {
			if err := insertPost(ctx, tx, post); err != nil {
				return err
			}
		}
		if poll != nil {
			return insertPoll(ctx, tx, *poll)
		}
		return nil
	})
	switch {
	case errors.Is(err, ErrProfileMissing):
		return ErrProfileMissing
	case isPgError(err, pgForeignKeyViolation), isPgError(err, pgRLSViolation):
		return ErrNotFound
	case err != nil:
		return fmt.Errorf("create posts: %w", err)
	}
	return nil
}

func insertPost(ctx context.Context, tx pgx.Tx, post PostRecord) error {
	embed, err := encodeEmbed(post.Embed)
	if err != nil {
		return err
	}
	_, err = tx.Exec(
		ctx,
		`INSERT INTO app.posts
			(id, author_id, parent_id, article_id, episode_id, category, city_label, sentiment, body, embed, created_at, updated_at)
		 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::jsonb, $11, $11)`,
		post.ID,
		post.AuthorID,
		post.ParentID,
		post.ArticleID,
		post.EpisodeID,
		string(post.Category),
		post.CityLabel,
		string(post.Sentiment),
		post.Body,
		embed,
		post.CreatedAt,
	)
	return err
}

func insertPoll(ctx context.Context, tx pgx.Tx, poll PollRecord) error {
	if _, err := tx.Exec(
		ctx,
		`INSERT INTO app.polls (id, post_id, author_id, ends_at) VALUES ($1, $2, $3, $4)`,
		poll.ID, poll.PostID, poll.AuthorID, poll.EndsAt,
	); err != nil {
		return err
	}
	for _, option := range poll.Options {
		if _, err := tx.Exec(
			ctx,
			`INSERT INTO app.poll_options (id, poll_id, author_id, position, label) VALUES ($1, $2, $3, $4, $5)`,
			option.ID, poll.ID, poll.AuthorID, option.Position, option.Label,
		); err != nil {
			return err
		}
	}
	return nil
}

// GetPost returns postID as viewer sees it, or ErrNotFound.
func (store *PostgresForumStore) GetPost(ctx context.Context, viewer, postID uuid.UUID) (Post, error) {
	var posts []Post
	err := store.withViewerTx(ctx, viewer, func(tx pgx.Tx) error {
		var err error
		posts, err = queryPosts(ctx, tx, viewer, postColumns+` WHERE p.id = $2`, nullableID(viewer), postID)
		return err
	})
	if err != nil {
		return Post{}, fmt.Errorf("get post: %w", err)
	}
	if len(posts) == 0 {
		return Post{}, ErrNotFound
	}
	return posts[0], nil
}

func (store *PostgresForumStore) ListFeed(ctx context.Context, viewer uuid.UUID, query FeedQuery) ([]Post, error) {
	var posts []Post
	err := store.withViewerTx(ctx, viewer, func(tx pgx.Tx) error {
		var err error
		posts, err = queryPosts(
			ctx, tx, viewer,
			postColumns+`
			 WHERE (CASE $5
			          WHEN 'replies' THEN p.parent_id IS NOT NULL
			          WHEN 'articles' THEN p.parent_id IS NULL AND p.article_id IS NOT NULL
			          ELSE p.parent_id IS NULL AND p.article_id IS NULL AND p.episode_id IS NULL
			        END)
			   AND ($2 = '' OR p.category = $2)
			   AND ($4 = '' OR pr.handle = $4)
			 ORDER BY p.created_at DESC, p.id DESC
			 LIMIT $3`,
			nullableID(viewer), string(query.Category), query.Limit, query.Author, string(query.Tab),
		)
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("list feed: %w", err)
	}
	return posts, nil
}

// ListReplies returns the direct replies to parentID, oldest first.
func (store *PostgresForumStore) ListReplies(ctx context.Context, viewer, parentID uuid.UUID, limit int) ([]Post, error) {
	var posts []Post
	err := store.withViewerTx(ctx, viewer, func(tx pgx.Tx) error {
		var err error
		posts, err = queryPosts(
			ctx, tx, viewer,
			postColumns+`
			 WHERE p.parent_id = $2
			 ORDER BY p.created_at, p.id
			 LIMIT $3`,
			nullableID(viewer), parentID, limit,
		)
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("list replies: %w", err)
	}
	return posts, nil
}

// articlePostOrders are the two fixed ORDER BY clauses for an article's
// takes; a sort picks one, so no request value is ever spliced into SQL.
// Engagement is every reaction, reply and repost a take has drawn, counted
// alike; the newest wins a tie so a fresh take isn't buried under equals.
var articlePostOrders = map[ArticleSort]string{
	ArticleSortTop: `
	 ORDER BY (rc.likes + rc.bulls + rc.bears + rp.total
	           + (SELECT count(*) FROM app.posts c WHERE c.parent_id = p.id)) DESC,
	          p.created_at DESC, p.id DESC`,
	ArticleSortLatest: `
	 ORDER BY p.created_at DESC, p.id DESC`,
}

// ListArticlePosts returns a page of the top-level takes on an article in
// the query's sort order.
func (store *PostgresForumStore) ListArticlePosts(ctx context.Context, viewer uuid.UUID, query ArticlePostsQuery) ([]Post, error) {
	order, ok := articlePostOrders[query.Sort]
	if !ok {
		return nil, fmt.Errorf("%w: unknown sort %q", ErrInvalidQuery, query.Sort)
	}
	var posts []Post
	err := store.withViewerTx(ctx, viewer, func(tx pgx.Tx) error {
		var err error
		posts, err = queryPosts(
			ctx, tx, viewer,
			postColumns+`
			 WHERE p.article_id = $2 AND p.parent_id IS NULL`+order+`
			 LIMIT $3 OFFSET $4`,
			nullableID(viewer), query.ArticleID, query.Limit, query.Offset,
		)
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("list article posts: %w", err)
	}
	return posts, nil
}

// ListEpisodePosts returns a page of the top-level comments on a podcast
// episode in the query's sort order.
func (store *PostgresForumStore) ListEpisodePosts(ctx context.Context, viewer uuid.UUID, query EpisodePostsQuery) ([]Post, error) {
	order, ok := articlePostOrders[query.Sort]
	if !ok {
		return nil, fmt.Errorf("%w: unknown sort %q", ErrInvalidQuery, query.Sort)
	}
	var posts []Post
	err := store.withViewerTx(ctx, viewer, func(tx pgx.Tx) error {
		var err error
		posts, err = queryPosts(
			ctx, tx, viewer,
			postColumns+`
			 WHERE p.episode_id = $2 AND p.parent_id IS NULL`+order+`
			 LIMIT $3 OFFSET $4`,
			nullableID(viewer), query.EpisodeID, query.Limit, query.Offset,
		)
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("list episode posts: %w", err)
	}
	return posts, nil
}

// UpdatePost applies edit to the actor's own post. Someone else's post
// returns ErrForbidden; a missing one ErrNotFound.
func (store *PostgresForumStore) UpdatePost(ctx context.Context, actor, postID uuid.UUID, edit PostEdit, at time.Time) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		if err := requireAuthor(ctx, tx, actor, postID); err != nil {
			return err
		}
		tag, err := tx.Exec(
			ctx,
			`UPDATE app.posts SET body = $3, sentiment = $4, updated_at = $5
			 WHERE id = $1 AND author_id = $2`,
			postID, actor, edit.Body, string(edit.Sentiment), at,
		)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrNotFound
		}
		return nil
	})
	return translateOwnedWrite("update post", err)
}

// DeletePost deletes the actor's own post. Its replies, reactions,
// reposts, shares and poll go with it (ON DELETE CASCADE).
func (store *PostgresForumStore) DeletePost(ctx context.Context, actor, postID uuid.UUID) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		if err := requireAuthor(ctx, tx, actor, postID); err != nil {
			return err
		}
		tag, err := tx.Exec(ctx, `DELETE FROM app.posts WHERE id = $1 AND author_id = $2`, postID, actor)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrNotFound
		}
		return nil
	})
	return translateOwnedWrite("delete post", err)
}

// requireAuthor distinguishes "no such post" (ErrNotFound) from "not your
// post" (ErrForbidden). Row-level security would silently skip someone
// else's row; this read makes the refusal explicit.
func requireAuthor(ctx context.Context, tx pgx.Tx, actor, postID uuid.UUID) error {
	var authorID uuid.UUID
	err := tx.QueryRow(ctx, `SELECT author_id FROM app.posts WHERE id = $1`, postID).Scan(&authorID)
	if errors.Is(err, pgx.ErrNoRows) {
		return ErrNotFound
	}
	if err != nil {
		return err
	}
	if authorID != actor {
		return ErrForbidden
	}
	return nil
}

// SetReaction creates or changes the actor's reaction on postID.
func (store *PostgresForumStore) SetReaction(ctx context.Context, actor, reactionID, postID uuid.UUID, kind ReactionKind) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.reactions (id, post_id, account_id, kind) VALUES ($1, $2, $3, $4)
			 ON CONFLICT (post_id, account_id) DO UPDATE SET kind = EXCLUDED.kind`,
			reactionID, postID, actor, string(kind),
		)
		return err
	})
	return translateOwnedWrite("set reaction", err)
}

// DeleteReaction removes the actor's reaction on postID, if any.
func (store *PostgresForumStore) DeleteReaction(ctx context.Context, actor, postID uuid.UUID) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM app.reactions WHERE post_id = $1 AND account_id = $2`, postID, actor)
		return err
	})
	return translateOwnedWrite("delete reaction", err)
}

// AddRepost records the actor's repost of postID; a repeat is a no-op.
func (store *PostgresForumStore) AddRepost(ctx context.Context, actor, repostID, postID uuid.UUID) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.reposts (id, post_id, account_id) VALUES ($1, $2, $3)
			 ON CONFLICT (post_id, account_id) DO NOTHING`,
			repostID, postID, actor,
		)
		return err
	})
	return translateOwnedWrite("add repost", err)
}

// DeleteRepost removes the actor's repost of postID, if any.
func (store *PostgresForumStore) DeleteRepost(ctx context.Context, actor, postID uuid.UUID) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM app.reposts WHERE post_id = $1 AND account_id = $2`, postID, actor)
		return err
	})
	return translateOwnedWrite("delete repost", err)
}

// AddShare records that the actor shared postID; each account counts once.
func (store *PostgresForumStore) AddShare(ctx context.Context, actor, shareID, postID uuid.UUID) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.shares (id, post_id, account_id) VALUES ($1, $2, $3)
			 ON CONFLICT (post_id, account_id) DO NOTHING`,
			shareID, postID, actor,
		)
		return err
	})
	return translateOwnedWrite("add share", err)
}

// AddView records that the browser behind viewerKey saw postID; each key
// counts once per post, signed in or not.
func (store *PostgresForumStore) AddView(ctx context.Context, viewer, postID uuid.UUID, viewerKey string) error {
	record := func(tx pgx.Tx) error {
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.post_views (post_id, viewer_key) VALUES ($1, $2)
			 ON CONFLICT (post_id, viewer_key) DO NOTHING`,
			postID, viewerKey,
		)
		return err
	}
	var err error
	if viewer != uuid.Nil {
		err = db.WithUserTx(ctx, store.DB, viewer.String(), record)
	} else {
		err = store.recordAnonymously(ctx, record)
	}
	return translateOwnedWrite("add view", err)
}

func (store *PostgresForumStore) recordAnonymously(ctx context.Context, record func(pgx.Tx) error) error {
	tx, err := store.DB.BeginTx(ctx, pgx.TxOptions{})
	if err != nil {
		return fmt.Errorf("begin write transaction: %w", err)
	}
	defer func() { _ = tx.Rollback(context.Background()) }()
	if err := record(tx); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

// SetVote creates or changes the actor's vote in pollID while it is open.
// An option from another poll returns ErrInvalidPoll.
func (store *PostgresForumStore) SetVote(ctx context.Context, actor, voteID, pollID, optionID uuid.UUID, at time.Time) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		if err := requireOpenPoll(ctx, tx, pollID, at); err != nil {
			return err
		}
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.poll_votes (id, poll_id, option_id, account_id) VALUES ($1, $2, $3, $4)
			 ON CONFLICT (poll_id, account_id) DO UPDATE SET option_id = EXCLUDED.option_id, created_at = now()`,
			voteID, pollID, optionID, actor,
		)
		if isPgError(err, pgForeignKeyViolation) {
			return fmt.Errorf("%w: that option isn't in this poll", ErrInvalidPoll)
		}
		return err
	})
	return translateOwnedWrite("set vote", err)
}

// DeleteVote removes the actor's vote in pollID while it is open.
func (store *PostgresForumStore) DeleteVote(ctx context.Context, actor, pollID uuid.UUID, at time.Time) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		if err := requireOpenPoll(ctx, tx, pollID, at); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `DELETE FROM app.poll_votes WHERE poll_id = $1 AND account_id = $2`, pollID, actor)
		return err
	})
	return translateOwnedWrite("delete vote", err)
}

func requireOpenPoll(ctx context.Context, tx pgx.Tx, pollID uuid.UUID, at time.Time) error {
	var endsAt time.Time
	err := tx.QueryRow(ctx, `SELECT ends_at FROM app.polls WHERE id = $1`, pollID).Scan(&endsAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return ErrNotFound
	}
	if err != nil {
		return err
	}
	if !at.Before(endsAt) {
		return ErrPollClosed
	}
	return nil
}

// translateOwnedWrite keeps PostgreSQL error codes inside the store: a
// foreign-key miss means the post doesn't exist, and a domain sentinel
// passes through unchanged.
func translateOwnedWrite(action string, err error) error {
	switch {
	case err == nil:
		return nil
	case errors.Is(err, ErrNotFound), errors.Is(err, ErrForbidden), errors.Is(err, ErrPollClosed), errors.Is(err, ErrInvalidPoll):
		return err
	case isPgError(err, pgForeignKeyViolation):
		return ErrNotFound
	default:
		return fmt.Errorf("%s: %w", action, err)
	}
}

// withViewerTx runs fn as viewer, or - for a signed-out visitor - in a
// read-only transaction with no user bound, where app.current_user_id() is
// NULL and only public rows are visible.
func (store *PostgresForumStore) withViewerTx(ctx context.Context, viewer uuid.UUID, fn func(pgx.Tx) error) error {
	if viewer != uuid.Nil {
		return db.WithUserTx(ctx, store.DB, viewer.String(), fn)
	}
	tx, err := store.DB.BeginTx(ctx, pgx.TxOptions{AccessMode: pgx.ReadOnly})
	if err != nil {
		return fmt.Errorf("begin read transaction: %w", err)
	}
	defer func() { _ = tx.Rollback(context.Background()) }()
	if err := fn(tx); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

// queryPosts runs a postColumns query and attaches each post's poll with a
// second query over the whole page (WHERE post_id = ANY), never one per
// post.
func queryPosts(ctx context.Context, tx pgx.Tx, viewer uuid.UUID, sql string, args ...any) ([]Post, error) {
	rows, err := tx.Query(ctx, sql, args...)
	if err != nil {
		return nil, err
	}
	posts, err := pgx.CollectRows(rows, scanPost)
	if err != nil {
		return nil, err
	}
	if len(posts) == 0 {
		return posts, nil
	}

	// Sent as text and cast, so the array encoding never depends on how the
	// driver maps a slice of uuid.UUID.
	ids := make([]string, len(posts))
	for index, post := range posts {
		ids[index] = post.ID.String()
	}
	polls, err := queryPolls(ctx, tx, viewer, ids)
	if err != nil {
		return nil, err
	}
	for index := range posts {
		if poll, ok := polls[posts[index].ID]; ok {
			posts[index].Poll = poll
		}
	}
	return posts, nil
}

func scanPost(row pgx.CollectableRow) (Post, error) {
	var post Post
	var parentID, articleID *uuid.UUID
	var episodeID *string
	var category, sentiment, mine string
	var embed []byte
	var likes, bulls, bears, replies, reposts, shares, views int64
	if err := row.Scan(
		&post.ID, &post.AuthorID, &parentID, &articleID, &episodeID, &post.Handle, &post.AvatarURL,
		&category, &post.CityLabel, &sentiment, &post.Body, &embed,
		&post.CreatedAt, &post.UpdatedAt,
		&likes, &bulls, &bears, &mine,
		&replies,
		&reposts, &post.Reposted,
		&shares,
		&views,
	); err != nil {
		return Post{}, err
	}
	if parentID != nil {
		post.ParentID = *parentID
	}
	if articleID != nil {
		post.ArticleID = *articleID
	}
	if episodeID != nil {
		post.EpisodeID = *episodeID
	}
	post.Category = Category(category)
	post.Sentiment = Sentiment(sentiment)
	post.MyReaction = ReactionKind(mine)
	post.Reactions = ReactionCounts{Like: int(likes), Bull: int(bulls), Bear: int(bears)}
	post.Replies = int(replies)
	post.Reposts = int(reposts)
	post.Shares = int(shares)
	post.Views = int(views)
	decoded, err := decodeEmbed(embed)
	if err != nil {
		return Post{}, err
	}
	post.Embed = decoded
	return post, nil
}

func queryPolls(ctx context.Context, tx pgx.Tx, viewer uuid.UUID, postIDs []string) (map[uuid.UUID]*Poll, error) {
	rows, err := tx.Query(
		ctx,
		`SELECT pl.post_id, pl.id, pl.ends_at, o.id, o.label,
		        (SELECT count(*) FROM app.poll_votes v WHERE v.option_id = o.id),
		        (SELECT v.option_id FROM app.poll_votes v WHERE v.poll_id = pl.id AND v.account_id = $2::uuid)
		 FROM app.polls pl
		 JOIN app.poll_options o ON o.poll_id = pl.id
		 WHERE pl.post_id = ANY($1::uuid[])
		 ORDER BY pl.post_id, o.position`,
		postIDs, nullableID(viewer),
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	polls := map[uuid.UUID]*Poll{}
	for rows.Next() {
		var postID, pollID, optionID uuid.UUID
		var myVote *uuid.UUID
		var endsAt time.Time
		var label string
		var votes int64
		if err := rows.Scan(&postID, &pollID, &endsAt, &optionID, &label, &votes, &myVote); err != nil {
			return nil, err
		}
		poll, ok := polls[postID]
		if !ok {
			poll = &Poll{ID: pollID, EndsAt: endsAt}
			if myVote != nil {
				poll.MyVote = *myVote
			}
			polls[postID] = poll
		}
		poll.Options = append(poll.Options, PollOption{ID: optionID, Label: label, Votes: int(votes)})
	}
	return polls, rows.Err()
}

func encodeEmbed(embed *Embed) (*string, error) {
	if embed == nil {
		return nil, nil
	}
	raw, err := json.Marshal(embed)
	if err != nil {
		return nil, fmt.Errorf("encode embed: %w", err)
	}
	text := string(raw)
	return &text, nil
}

func decodeEmbed(raw []byte) (*Embed, error) {
	if len(raw) == 0 {
		return nil, nil
	}
	var embed Embed
	if err := json.Unmarshal(raw, &embed); err != nil {
		return nil, fmt.Errorf("decode embed: %w", err)
	}
	return &embed, nil
}

// nullableID turns uuid.Nil (a signed-out viewer) into SQL NULL, so a
// "mine" comparison matches no row instead of the all-zero UUID.
func nullableID(id uuid.UUID) any {
	if id == uuid.Nil {
		return nil
	}
	return id
}

func isPgError(err error, code string) bool {
	var pgErr *pgconn.PgError
	return errors.As(err, &pgErr) && pgErr.Code == code
}
