package notifications

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

const maxPreferencesBody = 1 << 10

type PreferenceStore interface {
	ArticleEmails(ctx context.Context, accountID uuid.UUID) (bool, error)
	SetArticleEmails(ctx context.Context, accountID uuid.UUID, clerkUserID string, on bool) error
}

type PostgresPreferenceStore struct {
	DB *pgxpool.Pool
}

func NewPostgresPreferenceStore(pool *pgxpool.Pool) *PostgresPreferenceStore {
	return &PostgresPreferenceStore{DB: pool}
}

func (store *PostgresPreferenceStore) ArticleEmails(ctx context.Context, accountID uuid.UUID) (bool, error) {
	on := false
	err := db.WithUserTx(ctx, store.DB, accountID.String(), func(tx pgx.Tx) error {
		err := tx.QueryRow(
			ctx,
			`SELECT article_emails FROM app.notification_preferences WHERE account_id = $1`,
			accountID,
		).Scan(&on)
		if errors.Is(err, pgx.ErrNoRows) {
			return nil
		}
		return err
	})
	if err != nil {
		return false, fmt.Errorf("read article email preference: %w", err)
	}
	return on, nil
}

func (store *PostgresPreferenceStore) SetArticleEmails(ctx context.Context, accountID uuid.UUID, clerkUserID string, on bool) error {
	err := db.WithUserTx(ctx, store.DB, accountID.String(), func(tx pgx.Tx) error {
		_, err := tx.Exec(
			ctx,
			`INSERT INTO app.notification_preferences (account_id, clerk_user_id, article_emails)
			 VALUES ($1, $2, $3)
			 ON CONFLICT (account_id) DO UPDATE
			 SET article_emails = EXCLUDED.article_emails,
			     clerk_user_id = EXCLUDED.clerk_user_id,
			     updated_at = now()`,
			accountID,
			clerkUserID,
			on,
		)
		return err
	})
	if err != nil {
		return fmt.Errorf("save article email preference: %w", err)
	}
	return nil
}

func (store *PostgresPreferenceStore) ArticleEmailRecipients(ctx context.Context) ([]string, error) {
	var clerkUserIDs []string
	err := db.WithUserTx(ctx, store.DB, uuid.Nil.String(), func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `SELECT set_config('app.digest_run', 'on', true)`); err != nil {
			return err
		}
		rows, err := tx.Query(
			ctx,
			`SELECT clerk_user_id FROM app.notification_preferences WHERE article_emails ORDER BY account_id`,
		)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var clerkUserID string
			if err := rows.Scan(&clerkUserID); err != nil {
				return err
			}
			clerkUserIDs = append(clerkUserIDs, clerkUserID)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, fmt.Errorf("list article email recipients: %w", err)
	}
	return clerkUserIDs, nil
}

type PreferencesHandler struct {
	store PreferenceStore
}

func NewPreferencesHandler(store PreferenceStore) *PreferencesHandler {
	return &PreferencesHandler{store: store}
}

func (handler *PreferencesHandler) Routes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/me/notification-preferences", handler.Get)
	mux.HandleFunc("PUT /api/v1/me/notification-preferences", handler.Put)
}

type preferencesView struct {
	ArticleEmails bool `json:"article_emails"`
}

type preferencesUpdate struct {
	ArticleEmails *bool `json:"article_emails"`
}

func (handler *PreferencesHandler) Get(w http.ResponseWriter, r *http.Request) {
	accountID, ok := accounts.UserID(r.Context())
	if !ok {
		writePreferenceError(w, http.StatusUnauthorized, "authentication required")
		return
	}
	on, err := handler.store.ArticleEmails(r.Context(), accountID)
	if err != nil {
		slog.Error("Read notification preferences", "error", err)
		writePreferenceError(w, http.StatusInternalServerError, "could not load notification settings")
		return
	}
	writePreferences(w, on)
}

func (handler *PreferencesHandler) Put(w http.ResponseWriter, r *http.Request) {
	accountID, ok := accounts.UserID(r.Context())
	if !ok {
		writePreferenceError(w, http.StatusUnauthorized, "authentication required")
		return
	}
	clerkUserID, ok := accounts.ClerkUserID(r.Context())
	if !ok {
		writePreferenceError(w, http.StatusUnauthorized, "authentication required")
		return
	}
	var update preferencesUpdate
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxPreferencesBody))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&update); err != nil || update.ArticleEmails == nil {
		writePreferenceError(w, http.StatusBadRequest, "article_emails must be true or false")
		return
	}
	if err := handler.store.SetArticleEmails(r.Context(), accountID, clerkUserID, *update.ArticleEmails); err != nil {
		slog.Error("Save notification preferences", "error", err)
		writePreferenceError(w, http.StatusInternalServerError, "could not save notification settings")
		return
	}
	writePreferences(w, *update.ArticleEmails)
}

func writePreferences(w http.ResponseWriter, on bool) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(preferencesView{ArticleEmails: on})
}

func writePreferenceError(w http.ResponseWriter, status int, message string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": message})
}
