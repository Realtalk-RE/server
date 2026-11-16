package dealpolls

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// PostgresStore persists polls in app.deal_polls and app.deal_poll_votes.
type PostgresStore struct{ DB *pgxpool.Pool }

// NewPostgresStore returns a store backed by pool.
func NewPostgresStore(pool *pgxpool.Pool) *PostgresStore { return &PostgresStore{DB: pool} }

// pollColumns selects a poll as viewer ($1, NULL when signed out) sees it;
// counts are one lateral aggregate per row, so a page is one query.
const pollColumns = `
	SELECT p.id, p.market, p.prompt, p.listing_id, p.image, p.image_alt, p.price,
	       p.original_price, p.specs, p.created_at, p.closes_at, pr.handle, pr.avatar_url,
	       c.buy, c.pass, c.counter, COALESCE(m.answer, ''), COALESCE(m.reason, '')
	FROM app.deal_polls p
	JOIN app.profiles pr ON pr.id = p.author_id
	CROSS JOIN LATERAL (
	    SELECT count(*) FILTER (WHERE v.answer = 'buy') AS buy,
	           count(*) FILTER (WHERE v.answer = 'pass') AS pass,
	           count(*) FILTER (WHERE v.answer = 'counter') AS counter
	    FROM app.deal_poll_votes v WHERE v.poll_id = p.id
	) c
	LEFT JOIN app.deal_poll_votes m ON m.poll_id = p.id AND m.account_id = $1::uuid`

// List returns polls newest first; market "" means every market.
func (store *PostgresStore) List(ctx context.Context, viewer uuid.UUID, market string, limit int) ([]Poll, error) {
	var polls []Poll
	err := store.viewerTx(ctx, viewer, func(tx pgx.Tx) error {
		var err error
		polls, err = queryPolls(ctx, tx, pollColumns+`
			WHERE ($2 = '' OR p.market = $2)
			ORDER BY p.created_at DESC, p.id DESC
			LIMIT $3`, nullableID(viewer), market, limit)
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("list deal polls: %w", err)
	}
	return polls, nil
}

// Get returns one poll, or ErrNotFound.
func (store *PostgresStore) Get(ctx context.Context, viewer, id uuid.UUID) (Poll, error) {
	var polls []Poll
	err := store.viewerTx(ctx, viewer, func(tx pgx.Tx) error {
		var err error
		polls, err = queryPolls(ctx, tx, pollColumns+` WHERE p.id = $2`, nullableID(viewer), id)
		return err
	})
	if err != nil {
		return Poll{}, fmt.Errorf("get deal poll: %w", err)
	}
	if len(polls) == 0 {
		return Poll{}, ErrNotFound
	}
	return polls[0], nil
}

// Create inserts record as its author; ErrProfileMissing without a handle.
func (store *PostgresStore) Create(ctx context.Context, record PollRecord) error {
	err := db.WithUserTx(ctx, store.DB, record.AuthorID.String(), func(tx pgx.Tx) error {
		if err := requireProfile(ctx, tx, record.AuthorID); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO app.deal_polls (id, author_id, market, prompt, listing_id, image, image_alt,
			                           price, original_price, specs, created_at, closes_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)`,
			record.ID, record.AuthorID, record.Market, record.Prompt, record.Property.ListingID,
			record.Property.Image, record.Property.ImageAlt, record.Property.Price,
			record.Property.OriginalPrice, record.Property.Specs, record.Created, record.Closes,
		)
		return err
	})
	if errors.Is(err, ErrProfileMissing) {
		return err
	}
	if err != nil {
		return fmt.Errorf("create deal poll: %w", err)
	}
	return nil
}

// Delete removes the actor's own poll; anyone else's is ErrNotFound.
func (store *PostgresStore) Delete(ctx context.Context, actor, id uuid.UUID) error {
	var deleted int64
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM app.deal_polls WHERE id = $1 AND author_id = $2`, id, actor)
		deleted = tag.RowsAffected()
		return err
	})
	if err != nil {
		return fmt.Errorf("delete deal poll: %w", err)
	}
	if deleted == 0 {
		return ErrNotFound
	}
	return nil
}

// Vote upserts the actor's answer. A changed answer drops the old reason.
func (store *PostgresStore) Vote(ctx context.Context, actor, id uuid.UUID, answer Answer, at time.Time) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		if err := requireOpen(ctx, tx, id, at); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO app.deal_poll_votes (poll_id, account_id, answer, created_at, updated_at)
			VALUES ($1, $2, $3, $4, $4)
			ON CONFLICT (poll_id, account_id) DO UPDATE
			   SET answer = EXCLUDED.answer,
			       reason = CASE WHEN app.deal_poll_votes.answer = EXCLUDED.answer
			                     THEN app.deal_poll_votes.reason ELSE '' END,
			       updated_at = EXCLUDED.updated_at`,
			id, actor, string(answer), at)
		return err
	})
	return voteError("vote on deal poll", err)
}

// Unvote deletes the actor's vote. Not having voted is fine.
func (store *PostgresStore) Unvote(ctx context.Context, actor, id uuid.UUID, at time.Time) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		if err := requireOpen(ctx, tx, id, at); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `DELETE FROM app.deal_poll_votes WHERE poll_id = $1 AND account_id = $2`, id, actor)
		return err
	})
	return voteError("unvote deal poll", err)
}

// SetReason saves the actor's reason on their existing vote.
func (store *PostgresStore) SetReason(ctx context.Context, actor, id uuid.UUID, text string, at time.Time) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		if err := requireOpen(ctx, tx, id, at); err != nil {
			return err
		}
		if text != "" {
			// A reason is shown under a handle.
			if err := requireProfile(ctx, tx, actor); err != nil {
				return err
			}
		}
		tag, err := tx.Exec(ctx, `
			UPDATE app.deal_poll_votes SET reason = $3, updated_at = $4
			WHERE poll_id = $1 AND account_id = $2`, id, actor, text, at)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrNoVote
		}
		return nil
	})
	return voteError("save deal poll reason", err)
}

func voteError(action string, err error) error {
	switch {
	case err == nil:
		return nil
	case errors.Is(err, ErrNotFound), errors.Is(err, ErrClosed), errors.Is(err, ErrNoVote), errors.Is(err, ErrProfileMissing):
		return err
	default:
		return fmt.Errorf("%s: %w", action, err)
	}
}

func requireOpen(ctx context.Context, tx pgx.Tx, id uuid.UUID, at time.Time) error {
	var closes time.Time
	err := tx.QueryRow(ctx, `SELECT closes_at FROM app.deal_polls WHERE id = $1`, id).Scan(&closes)
	if errors.Is(err, pgx.ErrNoRows) {
		return ErrNotFound
	}
	if err != nil {
		return err
	}
	if !at.Before(closes) {
		return ErrClosed
	}
	return nil
}

func requireProfile(ctx context.Context, tx pgx.Tx, account uuid.UUID) error {
	var has bool
	if err := tx.QueryRow(ctx, `SELECT EXISTS(SELECT 1 FROM app.profiles WHERE id = $1)`, account).Scan(&has); err != nil {
		return err
	}
	if !has {
		return ErrProfileMissing
	}
	return nil
}

// queryPolls runs a pollColumns query, then loads every poll's latest
// reasons in one more query (WHERE poll_id = ANY), never one per poll.
func queryPolls(ctx context.Context, tx pgx.Tx, sql string, args ...any) ([]Poll, error) {
	rows, err := tx.Query(ctx, sql, args...)
	if err != nil {
		return nil, err
	}
	var polls []Poll
	for rows.Next() {
		var poll Poll
		var mine string
		if err := rows.Scan(
			&poll.ID, &poll.Market, &poll.Prompt, &poll.Property.ListingID, &poll.Property.Image,
			&poll.Property.ImageAlt, &poll.Property.Price, &poll.Property.OriginalPrice, &poll.Property.Specs,
			&poll.CreatedAt, &poll.ClosesAt, &poll.AuthorHandle, &poll.AuthorAvatar,
			&poll.Counts.Buy, &poll.Counts.Pass, &poll.Counts.Counter, &mine, &poll.MyReason,
		); err != nil {
			rows.Close()
			return nil, err
		}
		poll.Mine = Answer(mine)
		polls = append(polls, poll)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return nil, err
	}
	if len(polls) == 0 {
		return polls, nil
	}

	ids := make([]uuid.UUID, len(polls))
	index := map[uuid.UUID]int{}
	for i, poll := range polls {
		ids[i] = poll.ID
		index[poll.ID] = i
	}
	reasons, err := tx.Query(ctx, `
		SELECT r.poll_id, r.account_id, pr.handle, pr.avatar_url, r.answer, r.reason, r.updated_at
		FROM (
		    SELECT v.*, row_number() OVER (PARTITION BY v.poll_id ORDER BY v.updated_at DESC) AS rank
		    FROM app.deal_poll_votes v
		    WHERE v.poll_id = ANY($1) AND v.reason <> ''
		) r
		JOIN app.profiles pr ON pr.id = r.account_id
		WHERE r.rank <= $2
		ORDER BY r.poll_id, r.updated_at DESC`, ids, MaxReasons)
	if err != nil {
		return nil, err
	}
	defer reasons.Close()
	for reasons.Next() {
		var pollID uuid.UUID
		var reason Reason
		var answer string
		if err := reasons.Scan(&pollID, &reason.AccountID, &reason.Handle, &reason.AvatarURL, &answer, &reason.Text, &reason.At); err != nil {
			return nil, err
		}
		reason.Answer = Answer(answer)
		i := index[pollID]
		polls[i].Reasons = append(polls[i].Reasons, reason)
	}
	return polls, reasons.Err()
}

// viewerTx runs fn as viewer, or read-only with no user bound when signed
// out; every table here is public to read.
func (store *PostgresStore) viewerTx(ctx context.Context, viewer uuid.UUID, fn func(pgx.Tx) error) error {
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

func nullableID(id uuid.UUID) any {
	if id == uuid.Nil {
		return nil
	}
	return id
}
