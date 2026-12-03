package wishlist

import (
	"context"
	"fmt"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type PostgresWishlistStore struct{ DB *pgxpool.Pool }

func NewPostgresWishlistStore(pool *pgxpool.Pool) *PostgresWishlistStore {
	return &PostgresWishlistStore{DB: pool}
}

func (store *PostgresWishlistStore) List(ctx context.Context, actor uuid.UUID) ([]Item, error) {
	items := []Item{}
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT listing_id, market, title, specs, image, price, saved_at
			FROM app.wishlist_items
			WHERE account_id = $1
			ORDER BY saved_at DESC, listing_id`, actor)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var item Item
			var market string
			if err := rows.Scan(&item.ListingID, &market, &item.Title, &item.Specs, &item.Image, &item.Price, &item.SavedAt); err != nil {
				return err
			}
			item.Market = Market(market)
			items = append(items, item)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, fmt.Errorf("list wishlist: %w", err)
	}
	return items, nil
}

func (store *PostgresWishlistStore) Save(ctx context.Context, actor uuid.UUID, item Item, limit int) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		var count int
		var alreadySaved bool
		if err := tx.QueryRow(ctx, `
			SELECT count(*), COALESCE(bool_or(listing_id = $2), false)
			FROM app.wishlist_items
			WHERE account_id = $1`, actor, item.ListingID).Scan(&count, &alreadySaved); err != nil {
			return err
		}
		if !alreadySaved && count >= limit {
			return ErrFull
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO app.wishlist_items (account_id, listing_id, market, title, specs, image, price, saved_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
			ON CONFLICT (account_id, listing_id) DO UPDATE
			   SET market = EXCLUDED.market, title = EXCLUDED.title, specs = EXCLUDED.specs,
			       image = EXCLUDED.image, price = EXCLUDED.price`,
			actor, item.ListingID, string(item.Market), item.Title, item.Specs, item.Image, item.Price, item.SavedAt)
		return err
	})
	if err == ErrFull {
		return err
	}
	if err != nil {
		return fmt.Errorf("save to wishlist: %w", err)
	}
	return nil
}

func (store *PostgresWishlistStore) Remove(ctx context.Context, actor uuid.UUID, listingID string) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM app.wishlist_items WHERE account_id = $1 AND listing_id = $2`, actor, listingID)
		return err
	})
	if err != nil {
		return fmt.Errorf("remove from wishlist: %w", err)
	}
	return nil
}
