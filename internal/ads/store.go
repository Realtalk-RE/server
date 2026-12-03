package ads

import (
	"context"
	"errors"
	"fmt"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type PostgresAdStore struct{ DB *pgxpool.Pool }

func NewPostgresAdStore(pool *pgxpool.Pool) *PostgresAdStore { return &PostgresAdStore{DB: pool} }

const adColumns = `a.id, a.account_id, a.headline, a.body, a.cta, a.url, a.topic, a.status, a.created_at`

const spentCentsSQL = `
	(SELECT count(*)
	 FROM app.ad_events e
	 JOIN app.ads o ON o.id = e.ad_id
	 WHERE o.account_id = %s AND e.kind = 'impression') * $%d`

const toppedUpCentsSQL = `
	COALESCE((SELECT sum(t.amount_cents) FROM app.ad_topups t WHERE t.account_id = %s), 0)`

func balanceSQL(accountExpr string, priceParam int) string {
	return "(" + fmt.Sprintf(toppedUpCentsSQL, accountExpr) + " - " + fmt.Sprintf(spentCentsSQL, accountExpr, priceParam) + ")"
}

func (store *PostgresAdStore) CreateAd(ctx context.Context, ad Ad) error {
	err := db.WithUserTx(ctx, store.DB, ad.AccountID.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `
			INSERT INTO app.ads (id, account_id, headline, body, cta, url, topic, status, created_at)
			SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9
			WHERE (SELECT count(*) FROM app.ads WHERE account_id = $2) < $10`,
			ad.ID, ad.AccountID, ad.Headline, ad.Body, ad.CTA, ad.URL, ad.Topic, ad.Status, ad.CreatedAt, MaxAccountAds)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrTooManyAds
		}
		return nil
	})
	if errors.Is(err, ErrTooManyAds) {
		return err
	}
	if err != nil {
		return fmt.Errorf("insert ad: %w", err)
	}
	return nil
}

func (store *PostgresAdStore) AdsForAccount(ctx context.Context, accountID uuid.UUID, limit int) ([]Ad, error) {
	var ads []Ad
	err := db.WithUserTx(ctx, store.DB, accountID.String(), func(tx pgx.Tx) error {
		var err error
		ads, err = queryAds(ctx, tx, `
			SELECT `+adColumns+`, c.views, c.clicks
			FROM app.ads a
			CROSS JOIN LATERAL (
			    SELECT count(*) FILTER (WHERE e.kind = 'impression') AS views,
			           count(*) FILTER (WHERE e.kind = 'click') AS clicks
			    FROM app.ad_events e WHERE e.ad_id = a.id
			) c
			WHERE a.account_id = $1
			ORDER BY a.created_at DESC, a.id DESC
			LIMIT $2`, accountID, limit)
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("query account ads: %w", err)
	}
	return ads, nil
}

func (store *PostgresAdStore) BalanceCents(ctx context.Context, accountID uuid.UUID) (int64, error) {
	var balance int64
	err := db.WithUserTx(ctx, store.DB, accountID.String(), func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT `+balanceSQL("$1::uuid", 2), accountID, int64(PriceCentsPerView)).Scan(&balance)
	})
	if err != nil {
		return 0, fmt.Errorf("query ad balance: %w", err)
	}
	return balance, nil
}

func statusStrings(statuses []AdStatus) []string {
	values := make([]string, 0, len(statuses))
	for _, status := range statuses {
		values = append(values, string(status))
	}
	return values
}

func (store *PostgresAdStore) ChangeOwnStatus(ctx context.Context, accountID, adID uuid.UUID, from []AdStatus, to AdStatus) (bool, error) {
	changed := false
	err := db.WithUserTx(ctx, store.DB, accountID.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `
			UPDATE app.ads SET status = $3
			WHERE id = $2 AND account_id = $1 AND status = ANY($4)`,
			accountID, adID, to, statusStrings(from))
		changed = err == nil && tag.RowsAffected() > 0
		return err
	})
	if err != nil {
		return false, fmt.Errorf("update ad status: %w", err)
	}
	return changed, nil
}

func (store *PostgresAdStore) PendingAds(ctx context.Context, actor uuid.UUID, limit int) ([]Ad, error) {
	var ads []Ad
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		var err error
		ads, err = queryAds(ctx, tx, `
			SELECT `+adColumns+`, 0::bigint, 0::bigint
			FROM app.ads a
			WHERE a.status = 'pending'
			ORDER BY a.created_at, a.id
			LIMIT $1`, limit)
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("query pending ads: %w", err)
	}
	return ads, nil
}

func (store *PostgresAdStore) Review(ctx context.Context, actor, adID uuid.UUID, to AdStatus) (bool, error) {
	changed := false
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `UPDATE app.ads SET status = $2 WHERE id = $1 AND status = 'pending'`, adID, to)
		changed = err == nil && tag.RowsAffected() > 0
		return err
	})
	if err != nil {
		return false, fmt.Errorf("review ad: %w", err)
	}
	return changed, nil
}

func (store *PostgresAdStore) ServeAd(ctx context.Context, topic Topic, priceCentsPerView int64) (*Ad, error) {
	var ads []Ad
	err := store.readTx(ctx, func(tx pgx.Tx) error {
		var err error
		ads, err = queryAds(ctx, tx, `
			SELECT `+adColumns+`, 0::bigint, 0::bigint
			FROM app.ads a
			WHERE a.status = 'active' AND a.topic = $1
			  AND `+balanceSQL("a.account_id", 2)+` > 0
			ORDER BY random()
			LIMIT 1`, topic, priceCentsPerView)
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("query ad to serve: %w", err)
	}
	if len(ads) == 0 {
		return nil, nil
	}
	return &ads[0], nil
}

func (store *PostgresAdStore) RecordEvent(ctx context.Context, eventID, adID uuid.UUID, kind EventKind) error {
	_, err := store.DB.Exec(ctx,
		`INSERT INTO app.ad_events (id, ad_id, kind) VALUES ($1, $2, $3)`, eventID, adID, kind)
	if err != nil {
		return fmt.Errorf("insert ad event: %w", err)
	}
	return nil
}

func (store *PostgresAdStore) ActiveAdURL(ctx context.Context, adID uuid.UUID) (string, error) {
	var target string
	err := store.readTx(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT url FROM app.ads WHERE id = $1 AND status = 'active'`, adID).Scan(&target)
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return "", ErrNotFound
	}
	if err != nil {
		return "", fmt.Errorf("query ad url: %w", err)
	}
	return target, nil
}

func (store *PostgresAdStore) CreditTopUp(ctx context.Context, topUpID, accountID uuid.UUID, stripeSessionID string, amountCents int64) error {
	err := db.WithUserTx(ctx, store.DB, accountID.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO app.ad_topups (id, account_id, stripe_session_id, amount_cents)
			VALUES ($1, $2, $3, $4)
			ON CONFLICT (stripe_session_id) DO NOTHING`,
			topUpID, accountID, stripeSessionID, amountCents)
		return err
	})
	if err != nil {
		return fmt.Errorf("insert ad top-up: %w", err)
	}
	return nil
}

func (store *PostgresAdStore) readTx(ctx context.Context, fn func(pgx.Tx) error) error {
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

func queryAds(ctx context.Context, tx pgx.Tx, sql string, args ...any) ([]Ad, error) {
	rows, err := tx.Query(ctx, sql, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var ads []Ad
	for rows.Next() {
		var ad Ad
		if err := rows.Scan(&ad.ID, &ad.AccountID, &ad.Headline, &ad.Body, &ad.CTA, &ad.URL,
			&ad.Topic, &ad.Status, &ad.CreatedAt, &ad.Views, &ad.Clicks); err != nil {
			return nil, err
		}
		ads = append(ads, ad)
	}
	return ads, rows.Err()
}
