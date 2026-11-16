// Package metering counts the free article views and calculator runs a
// non-member gets each calendar month (ENG-699): 5 articles, 4 calculator
// runs. Members (a live Stripe subscription) are never counted or gated.
//
// The web app asks before showing an article or a calculator result
// (POST /api/v1/meter). Counting happens here, server side, so clearing the
// browser doesn't reset it; signed-out visitors are counted in the browser
// and asked to sign in at the limit.
package metering

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Kind is what is being counted.
type Kind string

const (
	KindArticle    Kind = "article"
	KindCalculator Kind = "calculator"
)

// Limits are the free uses per calendar month.
var Limits = map[Kind]int{
	KindArticle:    5,
	KindCalculator: 4,
}

// ErrInvalidUse is returned for an unknown kind or a missing/oversized item.
var ErrInvalidUse = errors.New("invalid meter use")

// Result is the answer to "may this account see this now?".
type Result struct {
	Allowed bool
	Member  bool
	Used    int // counted uses this month, including this one if allowed
	Limit   int
}

// Store records uses. Record counts item for accountID in period unless the
// account already used limit items this period; an item already counted
// this period is allowed again without counting twice.
type Store interface {
	Record(ctx context.Context, accountID uuid.UUID, kind Kind, item string, period time.Time, limit int, id uuid.UUID) (allowed bool, used int, err error)
}

// MembershipChecker says whether an account is a paying member.
type MembershipChecker interface {
	IsMember(ctx context.Context, accountID uuid.UUID) (bool, error)
}

// Service applies the free limits.
type Service struct {
	store   Store
	members MembershipChecker
	now     func() time.Time
	newID   func() uuid.UUID
}

// NewService returns a Service backed by store and members.
func NewService(store Store, members MembershipChecker) *Service {
	return &Service{store: store, members: members, now: time.Now, newID: uuid.New}
}

// Use counts one article view or calculator run for accountID, or says the
// free limit is reached. Members are always allowed and never counted.
func (service *Service) Use(ctx context.Context, accountID uuid.UUID, kind Kind, item string) (Result, error) {
	limit, ok := Limits[kind]
	if !ok || item == "" || len(item) > 255 {
		return Result{}, ErrInvalidUse
	}

	member, err := service.members.IsMember(ctx, accountID)
	if err != nil {
		return Result{}, fmt.Errorf("check membership: %w", err)
	}
	if member {
		return Result{Allowed: true, Member: true, Limit: limit}, nil
	}

	allowed, used, err := service.store.Record(ctx, accountID, kind, item, Period(service.now()), limit, service.newID())
	if err != nil {
		return Result{}, err
	}
	return Result{Allowed: allowed, Used: used, Limit: limit}, nil
}

// Period is the first day of t's month in UTC — the free uses reset then.
func Period(t time.Time) time.Time {
	t = t.UTC()
	return time.Date(t.Year(), t.Month(), 1, 0, 0, 0, 0, time.UTC)
}

// ------------------------------------------------------------------ store -- //

// PostgresStore persists uses in app.meter_uses under the account's RLS.
type PostgresStore struct{ DB *pgxpool.Pool }

// NewPostgresStore returns a store backed by pool.
func NewPostgresStore(pool *pgxpool.Pool) *PostgresStore { return &PostgresStore{DB: pool} }

// Record implements Store. A transaction-scoped advisory lock per account
// and kind serializes concurrent uses, so two quick requests can't both
// take the last free use.
func (store *PostgresStore) Record(ctx context.Context, accountID uuid.UUID, kind Kind, item string, period time.Time, limit int, id uuid.UUID) (bool, int, error) {
	var allowed bool
	var used int
	err := db.WithUserTx(ctx, store.DB, accountID.String(), func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `SELECT pg_advisory_xact_lock(hashtextextended($1, 0))`, "meter:"+accountID.String()+":"+string(kind)); err != nil {
			return fmt.Errorf("lock meter: %w", err)
		}
		var already bool
		if err := tx.QueryRow(
			ctx,
			`SELECT count(*), coalesce(bool_or(item = $4), false)
			 FROM app.meter_uses
			 WHERE account_id = $1 AND kind = $2 AND period = $3`,
			accountID, string(kind), period, item,
		).Scan(&used, &already); err != nil {
			return fmt.Errorf("count meter uses: %w", err)
		}
		if already {
			allowed = true
			return nil
		}
		if used >= limit {
			return nil
		}
		if _, err := tx.Exec(
			ctx,
			`INSERT INTO app.meter_uses (id, account_id, kind, item, period) VALUES ($1, $2, $3, $4, $5)`,
			id, accountID, string(kind), item, period,
		); err != nil {
			return fmt.Errorf("record meter use: %w", err)
		}
		allowed = true
		used++
		return nil
	})
	return allowed, used, err
}

// ------------------------------------------------------------------- http -- //

// HTTPHandler serves POST /api/v1/meter.
type HTTPHandler struct{ service *Service }

// NewHTTPHandler returns a handler backed by service.
func NewHTTPHandler(service *Service) *HTTPHandler { return &HTTPHandler{service: service} }

type useRequest struct {
	Kind Kind   `json:"kind"`
	Item string `json:"item"`
}

type useView struct {
	Allowed bool `json:"allowed"`
	Member  bool `json:"member"`
	Used    int  `json:"used"`
	Limit   int  `json:"limit"`
}

// Use handles POST /api/v1/meter for the authenticated account.
func (handler *HTTPHandler) Use(w http.ResponseWriter, r *http.Request) {
	accountID, ok := accounts.UserID(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
		return
	}

	var request useRequest
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4<<10))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&request); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON request")
		return
	}
	if err := decoder.Decode(&struct{}{}); err != io.EOF {
		writeError(w, http.StatusBadRequest, "request body must contain one JSON object")
		return
	}

	result, err := handler.service.Use(r.Context(), accountID, request.Kind, request.Item)
	if errors.Is(err, ErrInvalidUse) {
		writeError(w, http.StatusBadRequest, err.Error())
		return
	}
	if err != nil {
		slog.Error("Meter use", "error", err)
		writeError(w, http.StatusInternalServerError, "could not check your free uses")
		return
	}

	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(useView{Allowed: result.Allowed, Member: result.Member, Used: result.Used, Limit: result.Limit})
}

func writeError(w http.ResponseWriter, status int, message string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": message})
}
