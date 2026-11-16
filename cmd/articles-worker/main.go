// This is a one-shot command that fetches the real-estate news sources in
// internal/articles/sources.json (plus any extra feeds in ARTICLE_FEED_URLS),
// filters them (link cleanup, junk/off-topic/old items, the same story from
// two outlets), rewrites what's left into RealTalk's own voice, and stores
// it as pending_review. It is meant to be run on a schedule (e.g. a Railway
// cron service, hourly) rather than left running - see RAILWAY.md.
//
// Run it with:
//
//	go run ./cmd/articles-worker
//
// or, to see what a run would rewrite without touching the database or
// calling Claude:
//
//	go run ./cmd/articles-worker --dry-run
package main

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"os"
	"strconv"
	"strings"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
	"github.com/BetterGuests/BetterGuests-Server/internal/logging"
	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
)

func main() {
	logging.Configure()

	if err := run(); err != nil {
		slog.Error("Articles worker failed", "error", err)
		os.Exit(1)
	}
}

func run() error {
	sources, err := articles.DefaultSources()
	if err != nil {
		return err
	}
	sources = append(sources, articles.FeedSources(feedURLsFromEnv()...)...)

	if len(os.Args) > 1 && os.Args[1] == "--dry-run" {
		return dryRun(sources)
	}

	dbConfig, err := db.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("database config: %w", err)
	}
	claudeConfig, err := articles.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("anthropic config: %w", err)
	}
	rewriter := articles.NewAnthropicRewriter(claudeConfig)

	ctx, cancel := context.WithTimeout(context.Background(), workerRunTimeout)
	defer cancel()

	pool, err := db.Open(ctx, dbConfig)
	if err != nil {
		return fmt.Errorf("database connection: %w", err)
	}
	defer pool.Close()

	service := articles.NewArticleService(
		articles.NewRSSAtomFetcher(),
		rewriter,
		articles.NewPostgresArticleStore(pool),
	)
	if err := configure(service); err != nil {
		return err
	}
	if err := configurePictures(service); err != nil {
		return err
	}
	logStats(service.Ingest(ctx, sources))
	return nil
}

func configurePictures(service *articles.ArticleService) error {
	mirror, err := uploads.NewImageMirrorFromEnv()
	if errors.Is(err, uploads.ErrUploadsNotConfigured) {
		slog.Warn("S3_* is not set; stories will be ingested without pictures")
		return nil
	}
	if err != nil {
		return fmt.Errorf("picture storage: %w", err)
	}
	service.Images = mirror
	service.PageImages = articles.NewOGImageFinder(nil)
	return nil
}

const workerRunTimeout = 10 * time.Minute

// dryRun fetches and filters every source, then prints what a real run would
// send to Claude. Nothing is stored and no model is called.
func dryRun(sources []articles.Source) error {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
	defer cancel()
	printer := &printingRewriter{}
	service := articles.NewArticleService(articles.NewRSSAtomFetcher(), printer, emptyStore{})
	if err := configure(service); err != nil {
		return err
	}
	logStats(service.Ingest(ctx, sources))
	return nil
}

type printingRewriter struct{ n int }

func (p *printingRewriter) Rewrite(_ context.Context, item articles.FeedItem) (articles.RewrittenArticle, error) {
	p.n++
	fmt.Printf("%2d. [%s] %s\n    %s\n", p.n, item.SourceOutlet, item.Title, item.SourceURL)
	return articles.RewrittenArticle{Topic: "Investing", Headline: item.Title, Dek: "dry run"}, nil
}

type emptyStore struct{}

func (emptyStore) Exists(context.Context, string) (bool, error)   { return false, nil }
func (emptyStore) Insert(context.Context, articles.Article) error { return nil }
func (emptyStore) ListPublished(context.Context, int) ([]articles.Article, error) {
	return nil, nil
}

// configure applies the optional env settings shared by real and dry runs.
func configure(service *articles.ArticleService) error {
	if token := strings.TrimSpace(os.Getenv("X_BEARER_TOKEN")); token != "" {
		service.AddFetcher(articles.SourceKindXList, articles.NewXListFetcher(token))
	} else {
		slog.Warn("X_BEARER_TOKEN is not set; skipping X list sources")
	}
	if n, err := positiveIntFromEnv("ARTICLE_MAX_PER_RUN"); err != nil {
		return err
	} else if n > 0 {
		service.MaxPerRun = n
	}
	if n, err := positiveIntFromEnv("ARTICLE_MAX_AGE_HOURS"); err != nil {
		return err
	} else if n > 0 {
		service.MaxAge = time.Duration(n) * time.Hour
	}

	return nil
}

func logStats(stats articles.IngestStats) {
	slog.Info("Articles ingested",
		"fetched", stats.Fetched,
		"rewritten", stats.Rewritten,
		"already_seen", stats.AlreadySeen,
		"duplicate_story", stats.Duplicate,
		"off_topic", stats.OffTopic,
		"blocked", stats.Blocked,
		"too_old", stats.TooOld,
		"failed", stats.Failed,
		"ungrounded", stats.Ungrounded,
	)
}

// positiveIntFromEnv reads an optional whole-number setting; 0 means unset.
func positiveIntFromEnv(name string) (int, error) {
	raw := strings.TrimSpace(os.Getenv(name))
	if raw == "" {
		return 0, nil
	}
	n, err := strconv.Atoi(raw)
	if err != nil || n <= 0 {
		return 0, fmt.Errorf("%s must be a positive whole number", name)
	}
	return n, nil
}

// feedURLsFromEnv reads ARTICLE_FEED_URLS, an optional comma-separated list
// of extra RSS/Atom feed URLs on top of sources.json - handy for trying a
// feed on one deploy before adding it to the checked-in list.
func feedURLsFromEnv() []string {
	raw := os.Getenv("ARTICLE_FEED_URLS")
	var urls []string
	for _, part := range strings.Split(raw, ",") {
		trimmed := strings.TrimSpace(part)
		if trimmed != "" {
			urls = append(urls, trimmed)
		}
	}
	return urls
}
