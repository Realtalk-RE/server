package main

import (
	"context"
	"flag"
	"fmt"
	"log/slog"
	"os"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/BetterGuests/BetterGuests-Server/internal/logging"
	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

const runTimeout = 30 * time.Minute

type hotlinked struct {
	id       uuid.UUID
	imageURL string
}

func main() {
	logging.Configure()
	apply := flag.Bool("apply", false, "write the compressed photo links; without it nothing is stored or changed")
	flag.Parse()
	if err := run(*apply); err != nil {
		slog.Error("Listing photo backfill failed", "error", err)
		os.Exit(1)
	}
}

func run(apply bool) error {
	ctx, cancel := context.WithTimeout(context.Background(), runTimeout)
	defer cancel()

	dbConfig, err := db.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("database config: %w", err)
	}
	pool, err := db.Open(ctx, dbConfig)
	if err != nil {
		return fmt.Errorf("database connection: %w", err)
	}
	defer pool.Close()

	pending, err := listHotlinked(ctx, pool)
	if err != nil {
		return err
	}
	slog.Info("Listings with hotlinked photos", "count", len(pending), "apply", apply)
	if !apply {
		for _, item := range pending {
			fmt.Printf("%s  %s\n", item.id, item.imageURL)
		}
		return nil
	}
	mirror, err := uploads.NewImageMirrorFromEnv()
	if err != nil {
		return fmt.Errorf("picture storage: %w", err)
	}
	return compressAll(ctx, pool, mirror, pending)
}

func listHotlinked(ctx context.Context, pool *pgxpool.Pool) ([]hotlinked, error) {
	rows, err := pool.Query(ctx,
		`SELECT id, image_url FROM app.listings
		 WHERE image_url <> '' AND image_url NOT LIKE '%' || $1 || '/%'
		 ORDER BY created_at`, uploads.ArticleImageRoute)
	if err != nil {
		return nil, fmt.Errorf("list hotlinked photos: %w", err)
	}
	defer rows.Close()
	var found []hotlinked
	for rows.Next() {
		var item hotlinked
		if err := rows.Scan(&item.id, &item.imageURL); err != nil {
			return nil, err
		}
		found = append(found, item)
	}
	return found, rows.Err()
}

func compressAll(ctx context.Context, pool *pgxpool.Pool, mirror *uploads.ImageMirror, pending []hotlinked) error {
	var updated, failed int
	for _, item := range pending {
		stored, err := mirror.MirrorListingPhoto(ctx, item.imageURL)
		if err != nil {
			failed++
			slog.Warn("Photo left as is", "listing", item.id, "error", err)
			continue
		}
		if err := saveImageURL(ctx, pool, item.id, stored); err != nil {
			failed++
			slog.Warn("Photo link not saved", "listing", item.id, "error", err)
			continue
		}
		updated++
	}
	slog.Info("Listing photo backfill done", "updated", updated, "failed", failed)
	return nil
}

func saveImageURL(ctx context.Context, pool *pgxpool.Pool, id uuid.UUID, imageURL string) error {
	tag, err := pool.Exec(ctx, `UPDATE app.listings SET image_url = $1 WHERE id = $2`, imageURL, id)
	if err != nil {
		return err
	}
	if tag.RowsAffected() != 1 {
		return pgx.ErrNoRows
	}
	return nil
}
