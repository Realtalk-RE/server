package indexvotes

import (
	"context"
	"fmt"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type PostgresIndexVoteStore struct{ DB *pgxpool.Pool }

func NewPostgresIndexVoteStore(pool *pgxpool.Pool) *PostgresIndexVoteStore {
	return &PostgresIndexVoteStore{DB: pool}
}

func (store *PostgresIndexVoteStore) Tallies(ctx context.Context, viewer uuid.UUID) (map[Scope]Tally, error) {
	tallies := map[Scope]Tally{}
	err := store.viewerTx(ctx, viewer, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT scope,
			       count(*) FILTER (WHERE answer = 'buy'),
			       count(*) FILTER (WHERE answer = 'rent'),
			       COALESCE(max(answer) FILTER (WHERE account_id = $1::uuid), '')
			FROM app.index_votes
			GROUP BY scope`, nullableID(viewer))
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var scope, mine string
			var tally Tally
			if err := rows.Scan(&scope, &tally.Buy, &tally.Rent, &mine); err != nil {
				return err
			}
			tally.Mine = Answer(mine)
			tallies[Scope(scope)] = tally
		}
		return rows.Err()
	})
	if err != nil {
		return nil, fmt.Errorf("tally index votes: %w", err)
	}
	return tallies, nil
}

func (store *PostgresIndexVoteStore) Vote(ctx context.Context, actor uuid.UUID, scope Scope, answer Answer, at time.Time) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO app.index_votes (account_id, scope, answer, created_at, updated_at)
			VALUES ($1, $2, $3, $4, $4)
			ON CONFLICT (account_id, scope) DO UPDATE
			   SET answer = EXCLUDED.answer, updated_at = EXCLUDED.updated_at`,
			actor, string(scope), string(answer), at)
		return err
	})
	if err != nil {
		return fmt.Errorf("vote on index: %w", err)
	}
	return nil
}

func (store *PostgresIndexVoteStore) Unvote(ctx context.Context, actor uuid.UUID, scope Scope) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM app.index_votes WHERE account_id = $1 AND scope = $2`, actor, string(scope))
		return err
	})
	if err != nil {
		return fmt.Errorf("unvote on index: %w", err)
	}
	return nil
}

func (store *PostgresIndexVoteStore) viewerTx(ctx context.Context, viewer uuid.UUID, fn func(pgx.Tx) error) error {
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
