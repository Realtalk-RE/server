package articles

import (
	"context"
	"fmt"
	"time"

	"github.com/google/uuid"
)

func (store *PostgresArticleStore) Unemailed(ctx context.Context, since time.Time, limit int) ([]Article, error) {
	rows, err := store.DB.Query(
		ctx,
		`SELECT id, headline, dek, published_at
		 FROM app.articles
		 WHERE status = $1 AND emailed_at IS NULL AND published_at >= $2
		 ORDER BY published_at ASC
		 LIMIT $3`,
		string(StatusPublished),
		since,
		limit,
	)
	if err != nil {
		return nil, fmt.Errorf("list unemailed articles: %w", err)
	}
	defer rows.Close()

	var result []Article
	for rows.Next() {
		article := Article{Status: StatusPublished}
		if err := rows.Scan(&article.ID, &article.Headline, &article.Dek, &article.PublishedAt); err != nil {
			return nil, fmt.Errorf("scan unemailed article: %w", err)
		}
		result = append(result, article)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("list unemailed articles: %w", err)
	}
	return result, nil
}

func (store *PostgresArticleStore) MarkEmailed(ctx context.Context, ids []uuid.UUID) error {
	if len(ids) == 0 {
		return nil
	}
	if _, err := store.DB.Exec(
		ctx,
		`UPDATE app.articles SET emailed_at = now() WHERE id = ANY($1)`,
		ids,
	); err != nil {
		return fmt.Errorf("mark articles emailed: %w", err)
	}
	return nil
}
