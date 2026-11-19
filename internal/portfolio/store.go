package portfolio

import (
	"context"
	"fmt"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgtype"
	"github.com/jackc/pgx/v5/pgxpool"
)

type PostgresStore struct{ DB *pgxpool.Pool }

func NewPostgresStore(pool *pgxpool.Pool) *PostgresStore { return &PostgresStore{DB: pool} }

const propertyColumns = `id, name, address, city, market, property_type, units, purchase_price,
	current_value, loan_balance, monthly_rent, monthly_mortgage, monthly_expenses, created_at, updated_at,
	purchased_on, value_as_of`

func (store *PostgresStore) List(ctx context.Context, owner uuid.UUID) ([]Property, error) {
	var properties []Property
	err := db.WithUserTx(ctx, store.DB, owner.String(), func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT `+propertyColumns+`
			FROM app.portfolio_properties
			WHERE owner_id = $1
			ORDER BY created_at, id`, owner)
		if err != nil {
			return err
		}
		properties, err = pgx.CollectRows(rows, func(row pgx.CollectableRow) (Property, error) {
			var p Property
			var purchasedOn, valueAsOf pgtype.Date
			err := row.Scan(&p.ID, &p.Name, &p.Address, &p.City, &p.Market, &p.Type, &p.Units,
				&p.PurchasePrice, &p.CurrentValue, &p.LoanBalance, &p.MonthlyRent, &p.MonthlyMortgage,
				&p.MonthlyExpenses, &p.CreatedAt, &p.UpdatedAt, &purchasedOn, &valueAsOf)
			p.PurchasedOn = purchasedOn.Time
			p.ValueAsOf = valueAsOf.Time
			return p, err
		})
		return err
	})
	if err != nil {
		return nil, fmt.Errorf("list portfolio: %w", err)
	}
	return properties, nil
}

func (store *PostgresStore) Create(ctx context.Context, owner uuid.UUID, p Property) error {
	err := db.WithUserTx(ctx, store.DB, owner.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO app.portfolio_properties (id, owner_id, name, address, city, market, property_type,
				units, purchase_price, current_value, loan_balance, monthly_rent, monthly_mortgage,
				monthly_expenses, created_at, updated_at, purchased_on, value_as_of)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)`,
			p.ID, owner, p.Name, p.Address, p.City, p.Market, p.Type, p.Units, p.PurchasePrice,
			p.CurrentValue, p.LoanBalance, p.MonthlyRent, p.MonthlyMortgage, p.MonthlyExpenses,
			p.CreatedAt, p.UpdatedAt, nullDate(p.PurchasedOn), nullDate(p.ValueAsOf))
		return err
	})
	if err != nil {
		return fmt.Errorf("add portfolio property: %w", err)
	}
	return nil
}

func (store *PostgresStore) Update(ctx context.Context, owner uuid.UUID, p Property) (bool, error) {
	var found bool
	err := db.WithUserTx(ctx, store.DB, owner.String(), func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `
			UPDATE app.portfolio_properties
			SET name = $3, address = $4, city = $5, market = $6, property_type = $7, units = $8,
				purchase_price = $9, current_value = $10, loan_balance = $11, monthly_rent = $12,
				monthly_mortgage = $13, monthly_expenses = $14, updated_at = $15, purchased_on = $16,
				value_as_of = $17
			WHERE id = $1 AND owner_id = $2
			RETURNING created_at`,
			p.ID, owner, p.Name, p.Address, p.City, p.Market, p.Type, p.Units, p.PurchasePrice,
			p.CurrentValue, p.LoanBalance, p.MonthlyRent, p.MonthlyMortgage, p.MonthlyExpenses,
			p.UpdatedAt, nullDate(p.PurchasedOn), nullDate(p.ValueAsOf)).Scan(&p.CreatedAt)
		if err == pgx.ErrNoRows {
			return nil
		}
		found = err == nil
		return err
	})
	if err != nil {
		return false, fmt.Errorf("edit portfolio property: %w", err)
	}
	return found, nil
}

func (store *PostgresStore) Delete(ctx context.Context, owner, id uuid.UUID) (bool, error) {
	var found bool
	err := db.WithUserTx(ctx, store.DB, owner.String(), func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM app.portfolio_properties WHERE id = $1 AND owner_id = $2`, id, owner)
		found = tag.RowsAffected() > 0
		return err
	})
	if err != nil {
		return false, fmt.Errorf("remove portfolio property: %w", err)
	}
	return found, nil
}

func nullDate(t time.Time) pgtype.Date {
	return pgtype.Date{Time: t, Valid: !t.IsZero()}
}
