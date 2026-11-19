package notifications

import (
	"context"
	"fmt"
	"html"
	"log/slog"
	"strings"
	"time"

	"github.com/google/uuid"
)

const defaultDigestWindow = 24 * time.Hour

const maxDigestArticles = 20

type DigestArticle struct {
	ID       uuid.UUID
	Headline string
	Dek      string
	Path     string
}

type DigestArticles interface {
	Unemailed(ctx context.Context, since time.Time, limit int) ([]DigestArticle, error)
	MarkEmailed(ctx context.Context, ids []uuid.UUID) error
}

type DigestRecipients interface {
	ArticleEmailRecipients(ctx context.Context) ([]string, error)
}

type VerifiedEmailDirectory interface {
	VerifiedEmails(ctx context.Context, clerkUserID string) ([]string, error)
}

type Digest struct {
	Articles   DigestArticles
	Recipients DigestRecipients
	Directory  VerifiedEmailDirectory
	Sender     EmailSender
	SiteURL    string
	Window     time.Duration
	DryRun     bool
	Now        func() time.Time
}

type DigestResult struct {
	Articles   int
	Recipients int
	Sent       int
	Skipped    int
	Failed     int
}

func (digest *Digest) Run(ctx context.Context) (DigestResult, error) {
	now := time.Now
	if digest.Now != nil {
		now = digest.Now
	}
	window := digest.Window
	if window <= 0 {
		window = defaultDigestWindow
	}

	articles, err := digest.Articles.Unemailed(ctx, now().Add(-window), maxDigestArticles)
	if err != nil {
		return DigestResult{}, fmt.Errorf("find unemailed articles: %w", err)
	}
	result := DigestResult{Articles: len(articles)}
	if len(articles) == 0 {
		return result, nil
	}

	recipients, err := digest.Recipients.ArticleEmailRecipients(ctx)
	if err != nil {
		return result, err
	}
	result.Recipients = len(recipients)

	subject := digestSubject(articles)
	body := digestBody(strings.TrimRight(digest.SiteURL, "/"), articles)
	for _, clerkUserID := range recipients {
		address, ok := digest.addressFor(ctx, clerkUserID)
		if !ok {
			result.Skipped++
			continue
		}
		if digest.DryRun {
			slog.Info("Dry run: would send article digest", "articles", len(articles))
			result.Sent++
			continue
		}
		if err := digest.Sender.SendEmail(ctx, address, subject, body); err != nil {
			slog.Error("Send article digest", "error", err)
			result.Failed++
			continue
		}
		result.Sent++
	}

	if digest.DryRun {
		return result, nil
	}
	ids := make([]uuid.UUID, len(articles))
	for i, article := range articles {
		ids[i] = article.ID
	}
	if err := digest.Articles.MarkEmailed(ctx, ids); err != nil {
		return result, fmt.Errorf("mark articles emailed: %w", err)
	}
	return result, nil
}

func (digest *Digest) addressFor(ctx context.Context, clerkUserID string) (string, bool) {
	addresses, err := digest.Directory.VerifiedEmails(ctx, clerkUserID)
	if err != nil {
		slog.Warn("Look up recipient email", "error", err)
		return "", false
	}
	if len(addresses) == 0 {
		return "", false
	}
	return addresses[0], true
}

func digestSubject(articles []DigestArticle) string {
	if len(articles) == 1 {
		return articles[0].Headline
	}
	return fmt.Sprintf("%d new articles on RealTalk", len(articles))
}

func digestBody(siteURL string, articles []DigestArticle) string {
	var body strings.Builder
	for _, article := range articles {
		fmt.Fprintf(
			&body,
			`<h2><a href="%s%s">%s</a></h2><p>%s</p>`,
			html.EscapeString(siteURL),
			html.EscapeString(article.Path),
			html.EscapeString(article.Headline),
			html.EscapeString(article.Dek),
		)
	}
	fmt.Fprintf(
		&body,
		`<p>You get these because Article emails is on in your settings. <a href="%s/me/settings/notify">Turn it off</a>.</p>`,
		html.EscapeString(siteURL),
	)
	return body.String()
}
