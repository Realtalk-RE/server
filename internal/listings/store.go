package listings

import (
	"context"
	"errors"
	"fmt"
	"net/url"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// PostgresMemberStore persists member listings in app.listings.
type PostgresMemberStore struct{ DB *pgxpool.Pool }

// NewPostgresMemberStore returns a store backed by pool.
func NewPostgresMemberStore(pool *pgxpool.Pool) *PostgresMemberStore {
	return &PostgresMemberStore{DB: pool}
}

const listingColumns = `
	SELECT l.id, l.market, l.title, l.address, l.city, l.state, l.zip_code,
	       l.latitude, l.longitude, l.price, l.original_price, l.bedrooms,
	       l.bathrooms::float8, l.square_feet, l.property_type, l.units,
	       l.rent_estimate, l.listing_url, l.image_url, l.created_at,
	       pr.handle, pr.avatar_url, pr.verified, pr.created_at
	FROM app.listings l
	JOIN app.profiles pr ON pr.id = l.author_id`

// ListByMarket returns market's member listings, newest first.
func (store *PostgresMemberStore) ListByMarket(ctx context.Context, market Code, limit int) ([]Listing, error) {
	var result []Listing
	err := store.readTx(ctx, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, listingColumns+`
			WHERE l.market = $1
			ORDER BY l.created_at DESC, l.id DESC
			LIMIT $2`, string(market), limit)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			listing, err := scanListing(rows)
			if err != nil {
				return err
			}
			result = append(result, listing)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, fmt.Errorf("list listings: %w", err)
	}
	return result, nil
}

// Get returns one member listing, or ErrNotFound.
func (store *PostgresMemberStore) Get(ctx context.Context, id uuid.UUID) (Listing, error) {
	var listing Listing
	err := store.readTx(ctx, func(tx pgx.Tx) error {
		var err error
		listing, err = scanListing(tx.QueryRow(ctx, listingColumns+` WHERE l.id = $1`, id))
		return err
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return Listing{}, ErrNotFound
	}
	if err != nil {
		return Listing{}, fmt.Errorf("get listing: %w", err)
	}
	return listing, nil
}

// Create inserts record as its author. ErrProfileMissing when the author
// has no forum profile yet (a listing is shown under a handle).
func (store *PostgresMemberStore) Create(ctx context.Context, record ListingRecord) error {
	err := db.WithUserTx(ctx, store.DB, record.AuthorID.String(), func(tx pgx.Tx) error {
		var hasProfile bool
		if err := tx.QueryRow(ctx, `SELECT EXISTS(SELECT 1 FROM app.profiles WHERE id = $1)`, record.AuthorID).Scan(&hasProfile); err != nil {
			return err
		}
		if !hasProfile {
			return ErrProfileMissing
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO app.listings (
			    id, author_id, market, title, address, city, state, zip_code,
			    latitude, longitude, price, original_price, bedrooms, bathrooms,
			    square_feet, property_type, units, rent_estimate, listing_url, image_url, created_at
			) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21)`,
			record.ID, record.AuthorID, string(record.Market), record.Title, record.Address, record.City,
			record.State, record.ZipCode, record.Latitude, record.Longitude, record.Price,
			record.OriginalPrice, record.Bedrooms, record.Bathrooms, record.SquareFeet,
			record.PropertyType, record.Units, record.RentEstimate, record.ListingURL, record.ImageURL, record.CreatedAt,
		)
		return err
	})
	if errors.Is(err, ErrProfileMissing) {
		return ErrProfileMissing
	}
	if err != nil {
		return fmt.Errorf("create listing: %w", err)
	}
	return nil
}

// Delete removes actor's own listing. Someone else's listing is
// indistinguishable from a missing one: ErrNotFound either way.
func (store *PostgresMemberStore) Delete(ctx context.Context, actor, id uuid.UUID) error {
	var deleted int64
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM app.listings WHERE id = $1 AND author_id = $2`, id, actor)
		deleted = tag.RowsAffected()
		return err
	})
	if err != nil {
		return fmt.Errorf("delete listing: %w", err)
	}
	if deleted == 0 {
		return ErrNotFound
	}
	return nil
}

// readTx runs fn in a read-only transaction with no user bound; listings
// are public, so app.listings' select policy shows every row.
func (store *PostgresMemberStore) readTx(ctx context.Context, fn func(pgx.Tx) error) error {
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

func (source *RentCastSource) LookupAddress(ctx context.Context, address string) (Listing, error) {
	query := url.Values{}
	query.Set("address", address)
	query.Set("limit", "1")

	var active []rentcastListing
	err := source.get(ctx, "/listings/sale?"+query.Encode()+"&status=Active", &active)
	if err != nil && !errors.Is(err, errRentCastNotFound) {
		return Listing{}, fmt.Errorf("rentcast sale listing by address: %w", err)
	}
	if len(active) > 0 && hasCoordinates(active[0]) {
		return active[0].toListing(nearestMarket(active[0].Latitude, active[0].Longitude)), nil
	}

	var records []rentcastListing
	err = source.get(ctx, "/properties?"+query.Encode(), &records)
	if errors.Is(err, errRentCastNotFound) || (err == nil && (len(records) == 0 || !hasCoordinates(records[0]))) {
		return Listing{}, ErrNotFound
	}
	if err != nil {
		return Listing{}, fmt.Errorf("rentcast property by address: %w", err)
	}
	property := records[0].toListing(nearestMarket(records[0].Latitude, records[0].Longitude))
	property.Price = 0
	property.OriginalPrice = 0
	return property, nil
}

func hasCoordinates(item rentcastListing) bool {
	return item.Latitude != 0 || item.Longitude != 0
}

func scanListing(row pgx.Row) (Listing, error) {
	var (
		listing     Listing
		id          uuid.UUID
		market      string
		memberSince time.Time
		bedrooms    int16
		units       int16
	)
	err := row.Scan(
		&id, &market, &listing.Title, &listing.Address, &listing.City, &listing.State, &listing.ZipCode,
		&listing.Latitude, &listing.Longitude, &listing.Price, &listing.OriginalPrice, &bedrooms,
		&listing.Bathrooms, &listing.SquareFeet, &listing.PropertyType, &units,
		&listing.RentEstimate, &listing.ListingURL, &listing.ImageURL, &listing.ListedAt,
		&listing.PostedBy.Handle, &listing.PostedBy.AvatarURL, &listing.PostedBy.Verified, &memberSince,
	)
	if err != nil {
		return Listing{}, err
	}
	listing.ID = id.String()
	listing.Source = SourceMember
	listing.Market = Code(market)
	listing.Bedrooms = int(bedrooms)
	listing.Units = int(units)
	listing.ListingSite = SiteName(listing.ListingURL)
	listing.PostedBy.Name = "@" + listing.PostedBy.Handle
	listing.PostedBy.Meta = "Member since " + memberSince.Format("Jan 2006")
	return listing, nil
}
