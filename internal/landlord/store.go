package landlord

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/jackc/pgx/v5/pgxpool"
)

const pgUniqueViolation = "23505"

// PostgresStore persists the landlord tools.
type PostgresStore struct{ DB *pgxpool.Pool }

// NewPostgresStore returns a store backed by pool.
func NewPostgresStore(pool *pgxpool.Pool) *PostgresStore { return &PostgresStore{DB: pool} }

// M A N A G E R S --------------------------------- //

const managerColumns = `
	SELECT m.id, m.market, m.name, m.area, m.fees,
	       count(r.author_id)::int,
	       COALESCE(avg(r.pays_on_time), 0)::float8, COALESCE(avg(r.no_surprise_fees), 0)::float8,
	       COALESCE(avg(r.answers_fast), 0)::float8, COALESCE(avg(r.good_tenants), 0)::float8,
	       COALESCE(sum(r.months), 0)::int, COALESCE(sum(r.late_months), 0)::int
	FROM app.managers m
	LEFT JOIN app.manager_reviews r ON r.manager_id = m.id`

// ListManagers returns market's managers, most-reviewed first.
func (store *PostgresStore) ListManagers(ctx context.Context, viewer uuid.UUID, market string) ([]Manager, error) {
	var managers []Manager
	err := store.viewerTx(ctx, viewer, func(tx pgx.Tx) error {
		var err error
		managers, err = queryManagers(ctx, tx, viewer, managerColumns+`
			WHERE m.market = $1
			GROUP BY m.id
			ORDER BY count(r.author_id) DESC, lower(m.name)`, market)
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("list managers: %w", err)
	}
	return managers, nil
}

// GetManager returns one manager, or ErrNotFound.
func (store *PostgresStore) GetManager(ctx context.Context, viewer, id uuid.UUID) (Manager, error) {
	var managers []Manager
	err := store.viewerTx(ctx, viewer, func(tx pgx.Tx) error {
		var err error
		managers, err = queryManagers(ctx, tx, viewer, managerColumns+` WHERE m.id = $1 GROUP BY m.id`, id)
		return err
	})
	if err != nil {
		return Manager{}, fmt.Errorf("get manager: %w", err)
	}
	if len(managers) == 0 {
		return Manager{}, ErrNotFound
	}
	return managers[0], nil
}

// CreateManager lists a company; ErrDuplicate when the market has it.
func (store *PostgresStore) CreateManager(ctx context.Context, actor, id uuid.UUID, input NewManager, at time.Time) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		if err := requireProfile(ctx, tx, actor); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO app.managers (id, added_by, market, name, area, fees, created_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7)`,
			id, actor, input.Market, input.Name, input.Area, input.Fees, at)
		return err
	})
	switch {
	case errors.Is(err, ErrProfileMissing):
		return err
	case isPgError(err, pgUniqueViolation):
		return ErrDuplicate
	case err != nil:
		return fmt.Errorf("create manager: %w", err)
	}
	return nil
}

// SaveReview upserts the actor's review.
func (store *PostgresStore) SaveReview(ctx context.Context, actor, managerID uuid.UUID, input NewReview, at time.Time) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		if err := requireProfile(ctx, tx, actor); err != nil {
			return err
		}
		var exists bool
		if err := tx.QueryRow(ctx, `SELECT EXISTS(SELECT 1 FROM app.managers WHERE id = $1)`, managerID).Scan(&exists); err != nil {
			return err
		}
		if !exists {
			return ErrNotFound
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO app.manager_reviews (manager_id, author_id, pays_on_time, no_surprise_fees,
			    answers_fast, good_tenants, doors, months, late_months, body, created_at, updated_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11)
			ON CONFLICT (manager_id, author_id) DO UPDATE SET
			    pays_on_time = EXCLUDED.pays_on_time, no_surprise_fees = EXCLUDED.no_surprise_fees,
			    answers_fast = EXCLUDED.answers_fast, good_tenants = EXCLUDED.good_tenants,
			    doors = EXCLUDED.doors, months = EXCLUDED.months, late_months = EXCLUDED.late_months,
			    body = EXCLUDED.body, updated_at = EXCLUDED.updated_at`,
			managerID, actor, input.PaysOnTime, input.NoSurpriseFees, input.AnswersFast, input.GoodTenants,
			input.Doors, input.Months, input.LateMonths, input.Body, at)
		return err
	})
	switch {
	case errors.Is(err, ErrProfileMissing), errors.Is(err, ErrNotFound):
		return err
	case err != nil:
		return fmt.Errorf("save review: %w", err)
	}
	return nil
}

// DeleteReview removes the actor's review. Not having one is fine.
func (store *PostgresStore) DeleteReview(ctx context.Context, actor, managerID uuid.UUID) error {
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM app.manager_reviews WHERE manager_id = $1 AND author_id = $2`, managerID, actor)
		return err
	})
	if err != nil {
		return fmt.Errorf("delete review: %w", err)
	}
	return nil
}

func queryManagers(ctx context.Context, tx pgx.Tx, viewer uuid.UUID, sql string, args ...any) ([]Manager, error) {
	rows, err := tx.Query(ctx, sql, args...)
	if err != nil {
		return nil, err
	}
	var managers []Manager
	for rows.Next() {
		var m Manager
		if err := rows.Scan(&m.ID, &m.Market, &m.Name, &m.Area, &m.Fees, &m.Reviews,
			&m.Ratings.PaysOnTime, &m.Ratings.NoSurpriseFees, &m.Ratings.AnswersFast, &m.Ratings.GoodTenants,
			&m.Months, &m.LateMonths); err != nil {
			rows.Close()
			return nil, err
		}
		managers = append(managers, m)
	}
	rows.Close()
	if err := rows.Err(); err != nil || len(managers) == 0 {
		return managers, err
	}

	ids := make([]uuid.UUID, len(managers))
	index := map[uuid.UUID]int{}
	for i, m := range managers {
		ids[i], index[m.ID] = m.ID, i
	}
	// The newest review with words per manager, plus the viewer's own.
	reviews, err := tx.Query(ctx, `
		(SELECT DISTINCT ON (r.manager_id) false, r.manager_id, r.author_id, p.handle, p.avatar_url,
		        r.pays_on_time, r.no_surprise_fees, r.answers_fast, r.good_tenants,
		        r.doors, r.months, r.late_months, r.body, r.updated_at
		   FROM app.manager_reviews r JOIN app.profiles p ON p.id = r.author_id
		  WHERE r.manager_id = ANY($1) AND r.body <> ''
		  ORDER BY r.manager_id, r.updated_at DESC)
		UNION ALL
		(SELECT true, r.manager_id, r.author_id, p.handle, p.avatar_url,
		        r.pays_on_time, r.no_surprise_fees, r.answers_fast, r.good_tenants,
		        r.doors, r.months, r.late_months, r.body, r.updated_at
		   FROM app.manager_reviews r JOIN app.profiles p ON p.id = r.author_id
		  WHERE r.manager_id = ANY($1) AND r.author_id = $2::uuid)`, ids, nullableID(viewer))
	if err != nil {
		return nil, err
	}
	defer reviews.Close()
	for reviews.Next() {
		var mine bool
		var managerID uuid.UUID
		var r Review
		var a, b, c, d int16
		var doors, months, late int16
		if err := reviews.Scan(&mine, &managerID, &r.AuthorID, &r.Handle, &r.AvatarURL, &a, &b, &c, &d,
			&doors, &months, &late, &r.Body, &r.UpdatedAt); err != nil {
			return nil, err
		}
		r.Ratings = Ratings{float64(a), float64(b), float64(c), float64(d)}
		r.Doors, r.Months, r.LateMonths = int(doors), int(months), int(late)
		review := r
		if mine {
			managers[index[managerID]].Mine = &review
		} else {
			managers[index[managerID]].Featured = &review
		}
	}
	return managers, reviews.Err()
}

// P R I C E S ------------------------------------- //

// PriceZips calls app.price_zips: the only cross-member read.
func (store *PostgresStore) PriceZips(ctx context.Context) ([]ZipSummary, error) {
	var zips []ZipSummary
	err := store.viewerTx(ctx, uuid.Nil, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT zip_code, services FROM app.price_zips($1)`, MinReports)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var z ZipSummary
			if err := rows.Scan(&z.Zip, &z.Services); err != nil {
				return err
			}
			zips = append(zips, z)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, fmt.Errorf("price zips: %w", err)
	}
	return zips, nil
}

// PriceSummary calls app.price_summary for one zip.
func (store *PostgresStore) PriceSummary(ctx context.Context, zip string) ([]PriceLine, error) {
	var lines []PriceLine
	err := store.viewerTx(ctx, uuid.Nil, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT service, median, low, high, reports, latest FROM app.price_summary($1, $2)`, zip, MinReports)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var line PriceLine
			if err := rows.Scan(&line.Service, &line.Median, &line.Low, &line.High, &line.Reports, &line.Latest); err != nil {
				return err
			}
			lines = append(lines, line)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, fmt.Errorf("price summary: %w", err)
	}
	return lines, nil
}

// CreatePriceReport inserts the actor's report.
func (store *PostgresStore) CreatePriceReport(ctx context.Context, report PriceReport) error {
	err := db.WithUserTx(ctx, store.DB, report.Author.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO app.price_reports (id, author_id, zip_code, service, amount, paid_on, created_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7)`,
			report.ID, report.Author, report.Zip, report.Service, report.Amount, report.PaidOn, report.Created)
		return err
	})
	if err != nil {
		return fmt.Errorf("create price report: %w", err)
	}
	return nil
}

func (store *PostgresStore) DeletePriceReport(ctx context.Context, actor, id uuid.UUID) error {
	var deleted int64
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM app.price_reports WHERE id = $1 AND author_id = $2`, id, actor)
		deleted = tag.RowsAffected()
		return err
	})
	if err != nil {
		return fmt.Errorf("delete price report: %w", err)
	}
	if deleted == 0 {
		return ErrNotFound
	}
	return nil
}

// S H A R E D   D E A L S ------------------------- //

// CreateSharedDeal inserts a deal.
func (store *PostgresStore) CreateSharedDeal(ctx context.Context, deal SharedDeal) error {
	breakdown, err := json.Marshal(deal.Breakdown)
	if err != nil {
		return err
	}
	err = db.WithUserTx(ctx, store.DB, deal.AuthorID.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO app.shared_deals (id, token, author_id, sender_name, phone, image, image_alt,
			                             statement, breakdown, caption, created_at, expires_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)`,
			deal.ID, deal.Token, deal.AuthorID, deal.SenderName, deal.Phone, deal.Image, deal.ImageAlt,
			deal.Statement, breakdown, deal.Caption, deal.CreatedAt, deal.ExpiresAt)
		return err
	})
	if err != nil {
		return fmt.Errorf("create shared deal: %w", err)
	}
	return nil
}

// GetSharedDeal reads a live deal by token, signed out.
func (store *PostgresStore) GetSharedDeal(ctx context.Context, token string) (SharedDeal, error) {
	var deal SharedDeal
	err := store.viewerTx(ctx, uuid.Nil, func(tx pgx.Tx) error {
		var breakdown []byte
		err := tx.QueryRow(ctx, `
			SELECT id, token, author_id, sender_name, phone, image, image_alt, statement, breakdown,
			       caption, created_at, expires_at
			FROM app.shared_deals WHERE token = $1`, token).Scan(
			&deal.ID, &deal.Token, &deal.AuthorID, &deal.SenderName, &deal.Phone, &deal.Image, &deal.ImageAlt,
			&deal.Statement, &breakdown, &deal.Caption, &deal.CreatedAt, &deal.ExpiresAt)
		if err != nil {
			return err
		}
		return json.Unmarshal(breakdown, &deal.Breakdown)
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return SharedDeal{}, ErrNotFound
	}
	if err != nil {
		return SharedDeal{}, fmt.Errorf("get shared deal: %w", err)
	}
	return deal, nil
}

// DeleteSharedDeal removes the actor's own deal; anyone else's is ErrNotFound.
func (store *PostgresStore) DeleteSharedDeal(ctx context.Context, actor uuid.UUID, token string) error {
	var deleted int64
	err := db.WithUserTx(ctx, store.DB, actor.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM app.shared_deals WHERE token = $1 AND author_id = $2`, token, actor)
		deleted = tag.RowsAffected()
		return err
	})
	if err != nil {
		return fmt.Errorf("delete shared deal: %w", err)
	}
	if deleted == 0 {
		return ErrNotFound
	}
	return nil
}

// H E L P E R S ----------------------------------- //

func requireProfile(ctx context.Context, tx pgx.Tx, account uuid.UUID) error {
	var has bool
	if err := tx.QueryRow(ctx, `SELECT EXISTS(SELECT 1 FROM app.profiles WHERE id = $1)`, account).Scan(&has); err != nil {
		return err
	}
	if !has {
		return ErrProfileMissing
	}
	return nil
}

func (store *PostgresStore) viewerTx(ctx context.Context, viewer uuid.UUID, fn func(pgx.Tx) error) error {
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

func isPgError(err error, code string) bool {
	var pgErr *pgconn.PgError
	return errors.As(err, &pgErr) && pgErr.Code == code
}
