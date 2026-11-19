package main

import (
	"context"
	"flag"
	"fmt"
	"log/slog"
	"os"
	"strings"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
	"github.com/BetterGuests/BetterGuests-Server/internal/auth"
	"github.com/BetterGuests/BetterGuests-Server/internal/logging"
	"github.com/BetterGuests/BetterGuests-Server/internal/notifications"
	"github.com/google/uuid"
)

const runTimeout = 10 * time.Minute

func main() {
	logging.Configure()
	send := flag.Bool("send", false, "send the emails; without it nothing is sent or marked")
	flag.Parse()
	if err := run(*send); err != nil {
		slog.Error("Article digest failed", "error", err)
		os.Exit(1)
	}
}

func run(send bool) error {
	ctx, cancel := context.WithTimeout(context.Background(), runTimeout)
	defer cancel()

	siteURL := strings.TrimSpace(os.Getenv("BASE_URL"))
	if siteURL == "" {
		return fmt.Errorf("BASE_URL is required")
	}
	dbConfig, err := db.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("database config: %w", err)
	}
	clerkConfig, err := auth.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("clerk config: %w", err)
	}
	notificationsConfig, err := notifications.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("resend config: %w", err)
	}
	directory, err := auth.NewClerkEmailDirectory(clerkConfig)
	if err != nil {
		return fmt.Errorf("clerk email directory: %w", err)
	}
	pool, err := db.Open(ctx, dbConfig)
	if err != nil {
		return fmt.Errorf("database connection: %w", err)
	}
	defer pool.Close()

	digest := &notifications.Digest{
		Articles:   articleSource{store: articles.NewPostgresArticleStore(pool)},
		Recipients: notifications.NewPostgresPreferenceStore(pool),
		Directory:  directory,
		Sender:     notifications.NewResendEmailSender(notificationsConfig),
		SiteURL:    siteURL,
		DryRun:     !send,
	}
	result, err := digest.Run(ctx)
	slog.Info("Article digest",
		"send", send,
		"articles", result.Articles,
		"recipients", result.Recipients,
		"sent", result.Sent,
		"skipped", result.Skipped,
		"failed", result.Failed,
	)
	return err
}

type articleSource struct {
	store *articles.PostgresArticleStore
}

func (source articleSource) Unemailed(ctx context.Context, since time.Time, limit int) ([]notifications.DigestArticle, error) {
	found, err := source.store.Unemailed(ctx, since, limit)
	if err != nil {
		return nil, err
	}
	result := make([]notifications.DigestArticle, len(found))
	for i, article := range found {
		result[i] = notifications.DigestArticle{
			ID:       article.ID,
			Headline: article.Headline,
			Dek:      article.Dek,
			Path:     "/news/" + articles.Slug(article),
		}
	}
	return result, nil
}

func (source articleSource) MarkEmailed(ctx context.Context, ids []uuid.UUID) error {
	return source.store.MarkEmailed(ctx, ids)
}
