package articles

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type PostgresArticleStore struct {
	DB    *pgxpool.Pool
	newID func() uuid.UUID
}

func NewPostgresArticleStore(pool *pgxpool.Pool) *PostgresArticleStore {
	return &PostgresArticleStore{DB: pool, newID: uuid.New}
}

// Exists reports whether sourceURL has already been ingested.
func (store *PostgresArticleStore) Exists(ctx context.Context, sourceURL string) (bool, error) {
	var found bool
	if err := store.DB.QueryRow(
		ctx,
		`SELECT EXISTS(SELECT 1 FROM app.articles WHERE source_url = $1)`,
		sourceURL,
	).Scan(&found); err != nil {
		return false, fmt.Errorf("check article exists: %w", err)
	}
	return found, nil
}

// Insert adds a newly rewritten article. ON CONFLICT DO NOTHING makes this
// safe against a concurrent worker run racing the same source_url past the
// Exists check.
func (store *PostgresArticleStore) Insert(ctx context.Context, article Article) error {
	if _, err := store.DB.Exec(
		ctx,
		`INSERT INTO app.articles
			(id, source_url, source_outlet, topic, headline, dek, sentiment, sentiment_label, body, status, published_at)
		 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
		 ON CONFLICT (source_url) DO NOTHING`,
		article.ID,
		article.SourceURL,
		article.SourceOutlet,
		article.Topic,
		article.Headline,
		article.Dek,
		article.Sentiment,
		article.SentimentLabel,
		encodeBody(article.Body),
		string(article.Status),
		article.PublishedAt,
	); err != nil {
		return fmt.Errorf("insert article: %w", err)
	}
	return nil
}

// ListPublished returns the most recently published articles, newest first.
func (store *PostgresArticleStore) ListPublished(ctx context.Context, limit int) ([]Article, error) {
	rows, err := store.DB.Query(
		ctx,
		`SELECT id, source_url, source_outlet, topic, headline, dek, sentiment, sentiment_label, body, status, published_at
		 FROM app.articles
		 WHERE status = $1
		 ORDER BY published_at DESC
		 LIMIT $2`,
		string(StatusPublished),
		limit,
	)
	if err != nil {
		return nil, fmt.Errorf("list published articles: %w", err)
	}
	defer rows.Close()

	var result []Article
	for rows.Next() {
		var article Article
		var status string
		var body []byte
		if err := rows.Scan(
			&article.ID,
			&article.SourceURL,
			&article.SourceOutlet,
			&article.Topic,
			&article.Headline,
			&article.Dek,
			&article.Sentiment,
			&article.SentimentLabel,
			&body,
			&status,
			&article.PublishedAt,
		); err != nil {
			return nil, fmt.Errorf("scan article: %w", err)
		}
		article.Status = Status(status)
		article.Body = decodeBody(body)
		result = append(result, article)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("list published articles: %w", err)
	}
	return result, nil
}

// GetPublished returns the published article with id, or nil if there is
// none (unknown, or still pending review).
func (store *PostgresArticleStore) GetPublished(ctx context.Context, id uuid.UUID) (*Article, error) {
	var article Article
	var status string
	var body []byte
	err := store.DB.QueryRow(
		ctx,
		`SELECT id, source_url, source_outlet, topic, headline, dek, sentiment, sentiment_label, body, status, published_at
		 FROM app.articles
		 WHERE id = $1 AND status = $2`,
		id,
		string(StatusPublished),
	).Scan(
		&article.ID,
		&article.SourceURL,
		&article.SourceOutlet,
		&article.Topic,
		&article.Headline,
		&article.Dek,
		&article.Sentiment,
		&article.SentimentLabel,
		&body,
		&status,
		&article.PublishedAt,
	)
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, fmt.Errorf("get published article: %w", err)
	}
	article.Status = Status(status)
	article.Body = decodeBody(body)
	return &article, nil
}

// ListByStatus returns articles in status, newest first, capped at limit.
// Reading pending_review and rejected rows depends on the
// articles_select_review policy (migration 00007).
func (store *PostgresArticleStore) ListByStatus(ctx context.Context, status Status, limit int) ([]Article, error) {
	rows, err := store.DB.Query(
		ctx,
		`SELECT id, source_url, source_outlet, topic, headline, dek, sentiment, sentiment_label, body, status, published_at
		 FROM app.articles
		 WHERE status = $1
		 ORDER BY published_at DESC
		 LIMIT $2`,
		string(status),
		limit,
	)
	if err != nil {
		return nil, fmt.Errorf("list articles by status: %w", err)
	}
	defer rows.Close()

	var result []Article
	for rows.Next() {
		var article Article
		var rowStatus string
		var body []byte
		if err := rows.Scan(
			&article.ID,
			&article.SourceURL,
			&article.SourceOutlet,
			&article.Topic,
			&article.Headline,
			&article.Dek,
			&article.Sentiment,
			&article.SentimentLabel,
			&body,
			&rowStatus,
			&article.PublishedAt,
		); err != nil {
			return nil, fmt.Errorf("scan article: %w", err)
		}
		article.Status = Status(rowStatus)
		article.Body = decodeBody(body)
		result = append(result, article)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("list articles by status: %w", err)
	}
	return result, nil
}

// SetStatus moves one article to status. It reports false when there is no
// article with id.
func (store *PostgresArticleStore) SetStatus(ctx context.Context, id uuid.UUID, status Status) (bool, error) {
	tag, err := store.DB.Exec(
		ctx,
		`UPDATE app.articles SET status = $2 WHERE id = $1`,
		id,
		string(status),
	)
	if err != nil {
		return false, fmt.Errorf("set article status: %w", err)
	}
	return tag.RowsAffected() == 1, nil
}

func encodeBody(sections []Section) []byte {
	if len(sections) == 0 {
		return []byte("[]")
	}
	encoded, err := json.Marshal(sections)
	if err != nil {
		return []byte("[]")
	}
	return encoded
}

func decodeBody(raw []byte) []Section {
	var elements []json.RawMessage
	if len(raw) == 0 || json.Unmarshal(raw, &elements) != nil {
		return nil
	}
	sections := make([]Section, 0, len(elements))
	for _, element := range elements {
		var probe struct {
			Parts json.RawMessage `json:"parts"`
		}
		if json.Unmarshal(element, &probe) != nil {
			return nil
		}
		if probe.Parts != nil {
			var section Section
			if json.Unmarshal(element, &section) != nil {
				return nil
			}
			sections = append(sections, section)
			continue
		}
		var block Block
		if json.Unmarshal(element, &block) != nil {
			return nil
		}
		sections = append(sections, Section{Layout: LayoutStack, Parts: []Block{block}})
	}
	return sections
}

func stackSections(blocks []Block) []Section {
	if len(blocks) == 0 {
		return nil
	}
	return []Section{{Layout: LayoutStack, Parts: blocks}}
}

const articleColumns = `id, source_url, source_outlet, topic, headline, dek, sentiment, sentiment_label, body, status, published_at`

func scanArticle(row pgx.Row) (*Article, error) {
	var article Article
	var status string
	var body []byte
	if err := row.Scan(
		&article.ID,
		&article.SourceURL,
		&article.SourceOutlet,
		&article.Topic,
		&article.Headline,
		&article.Dek,
		&article.Sentiment,
		&article.SentimentLabel,
		&body,
		&status,
		&article.PublishedAt,
	); err != nil {
		return nil, err
	}
	article.Status = Status(status)
	article.Body = decodeBody(body)
	return &article, nil
}

func (store *PostgresArticleStore) Get(ctx context.Context, id uuid.UUID) (*Article, error) {
	article, err := scanArticle(store.DB.QueryRow(ctx, `SELECT `+articleColumns+` FROM app.articles WHERE id = $1`, id))
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, fmt.Errorf("get article: %w", err)
	}
	return article, nil
}

func (store *PostgresArticleStore) UpdateContent(ctx context.Context, id uuid.UUID, edit ArticleEdit, author EditAuthor) (*Article, error) {
	tx, err := store.DB.Begin(ctx)
	if err != nil {
		return nil, fmt.Errorf("begin article edit: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()

	tag, err := tx.Exec(
		ctx,
		`INSERT INTO app.article_revisions (id, article_id, topic, headline, dek, body, edited_by, edited_via)
		 SELECT $2, id, topic, headline, dek, body, $3, $4
		 FROM app.articles
		 WHERE id = $1`,
		id,
		store.newID(),
		author.ClerkUserID,
		string(author.Via),
	)
	if err != nil {
		return nil, fmt.Errorf("save article revision: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return nil, nil
	}

	article, err := scanArticle(tx.QueryRow(
		ctx,
		`UPDATE app.articles
		 SET topic = $2, headline = $3, dek = $4, body = $5
		 WHERE id = $1
		 RETURNING `+articleColumns,
		id,
		edit.Topic,
		edit.Headline,
		edit.Dek,
		encodeBody(edit.Body),
	))
	if err != nil {
		return nil, fmt.Errorf("update article content: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return nil, fmt.Errorf("commit article edit: %w", err)
	}
	return article, nil
}

const revisionColumns = `id, article_id, topic, headline, dek, body, edited_by, edited_via, created_at`

func scanRevision(row pgx.Row) (Revision, error) {
	var revision Revision
	var via string
	var body []byte
	if err := row.Scan(
		&revision.ID,
		&revision.ArticleID,
		&revision.Content.Topic,
		&revision.Content.Headline,
		&revision.Content.Dek,
		&body,
		&revision.EditedBy,
		&via,
		&revision.SavedAt,
	); err != nil {
		return Revision{}, err
	}
	revision.EditedVia = EditChannel(via)
	revision.Content.Body = decodeBody(body)
	return revision, nil
}

func (store *PostgresArticleStore) ListRevisions(ctx context.Context, articleID uuid.UUID, limit int) ([]Revision, error) {
	rows, err := store.DB.Query(
		ctx,
		`SELECT `+revisionColumns+`
		 FROM app.article_revisions
		 WHERE article_id = $1
		 ORDER BY created_at DESC
		 LIMIT $2`,
		articleID,
		limit,
	)
	if err != nil {
		return nil, fmt.Errorf("list article revisions: %w", err)
	}
	defer rows.Close()

	var result []Revision
	for rows.Next() {
		revision, err := scanRevision(rows)
		if err != nil {
			return nil, fmt.Errorf("scan article revision: %w", err)
		}
		result = append(result, revision)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("list article revisions: %w", err)
	}
	return result, nil
}

func (store *PostgresArticleStore) GetRevision(ctx context.Context, articleID, revisionID uuid.UUID) (*Revision, error) {
	revision, err := scanRevision(store.DB.QueryRow(
		ctx,
		`SELECT `+revisionColumns+` FROM app.article_revisions WHERE id = $1 AND article_id = $2`,
		revisionID,
		articleID,
	))
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, fmt.Errorf("get article revision: %w", err)
	}
	return &revision, nil
}
