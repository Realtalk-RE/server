package payments

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	stripe "github.com/stripe/stripe-go/v84"
)

// The account-facing billing routes behind the web app's Settings › Plan
// and billing screen: what plan the signed-in account is on, and a link to
// Stripe's hosted customer portal to change the card, see receipts or
// cancel. Card details and receipts never pass through this server.

// SubscriptionReader reads an account's current subscription.
type SubscriptionReader interface {
	// CurrentSubscription returns the account's most recently updated
	// subscription, or nil if it has never subscribed.
	CurrentSubscription(ctx context.Context, actingUserID string, accountID uuid.UUID) (*Subscription, error)
}

// PortalSessionCreator creates a hosted Stripe customer portal session and
// returns its URL.
type PortalSessionCreator interface {
	CreatePortalSession(ctx context.Context, customerID, returnURL string) (string, error)
}

// EnableBilling turns on GET /api/v1/me/billing and POST
// /api/v1/billing-portal-sessions. prices may be nil, in which case the
// plan is reported without its amount.
func (handler *HTTPHandler) EnableBilling(reader SubscriptionReader, portal PortalSessionCreator, prices PriceFetcher) {
	handler.subscriptionReader = reader
	handler.portal = portal
	handler.prices = prices
}

// billingView is the JSON shape of GET /api/v1/me/billing. Plan is null
// for an account that has never subscribed.
type billingView struct {
	Plan *planView `json:"plan"`
}

type planView struct {
	Status           string     `json:"status"`
	PriceID          string     `json:"price_id"`
	UnitAmount       *int64     `json:"unit_amount"`
	Currency         string     `json:"currency,omitempty"`
	Interval         string     `json:"interval,omitempty"`
	CurrentPeriodEnd *time.Time `json:"current_period_end"`
}

// Billing handles GET /api/v1/me/billing for the authenticated account.
func (handler *HTTPHandler) Billing(w http.ResponseWriter, r *http.Request) {
	accountID, ok := accounts.UserID(r.Context())
	if !ok {
		writePaymentError(w, http.StatusUnauthorized, "authentication required")
		return
	}
	if handler.subscriptionReader == nil {
		writePaymentError(w, http.StatusNotFound, "billing is not enabled")
		return
	}

	subscription, err := handler.subscriptionReader.CurrentSubscription(r.Context(), accountID.String(), accountID)
	if err != nil {
		slog.Error("Read subscription", "error", err)
		writePaymentError(w, http.StatusInternalServerError, "could not load billing")
		return
	}

	view := billingView{}
	if subscription != nil {
		plan := &planView{
			Status:           subscription.Status,
			PriceID:          subscription.PriceID,
			CurrentPeriodEnd: subscription.CurrentPeriodEnd,
		}
		if handler.prices != nil && subscription.PriceID != "" {
			// The amount is shown, not charged, so a Stripe hiccup only
			// drops it from the response rather than failing the request.
			if price, err := handler.prices.FetchPrice(r.Context(), subscription.PriceID); err == nil {
				plan.UnitAmount = &price.UnitAmount
				plan.Currency = price.Currency
				plan.Interval = price.Interval
			} else {
				slog.Warn("Fetch plan price", "error", err)
			}
		}
		view.Plan = plan
	}

	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(view)
}

// CreatePortalSession handles POST /api/v1/billing-portal-sessions. It only
// ever opens the portal for the authenticated account's own Stripe
// customer, and returns the browser to Settings on the trusted web origin.
func (handler *HTTPHandler) CreatePortalSession(w http.ResponseWriter, r *http.Request) {
	accountID, ok := accounts.UserID(r.Context())
	if !ok {
		writePaymentError(w, http.StatusUnauthorized, "authentication required")
		return
	}
	if handler.subscriptionReader == nil || handler.portal == nil {
		writePaymentError(w, http.StatusNotFound, "billing is not enabled")
		return
	}

	subscription, err := handler.subscriptionReader.CurrentSubscription(r.Context(), accountID.String(), accountID)
	if err != nil {
		slog.Error("Read subscription", "error", err)
		writePaymentError(w, http.StatusInternalServerError, "could not open billing")
		return
	}
	if subscription == nil || subscription.StripeCustomerID == "" {
		writePaymentError(w, http.StatusConflict, "no plan to manage yet")
		return
	}

	url, err := handler.portal.CreatePortalSession(r.Context(), subscription.StripeCustomerID, handler.returnOrigin(r)+"/me/settings/billing")
	if err != nil {
		slog.Error("Create billing portal session", "error", err)
		writePaymentError(w, http.StatusInternalServerError, "could not open billing")
		return
	}

	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]string{"url": url})
}

// CurrentSubscription returns accountID's most recently updated
// subscription row, read under that account's row-level security.
func (store *PostgresSubscriptionStore) CurrentSubscription(ctx context.Context, actingUserID string, accountID uuid.UUID) (*Subscription, error) {
	var subscription *Subscription
	err := db.WithUserTx(ctx, store.DB, actingUserID, func(tx pgx.Tx) error {
		var s Subscription
		err := tx.QueryRow(
			ctx,
			`SELECT id, account_id, stripe_customer_id, stripe_subscription_id, price_id, status, current_period_end
			 FROM app.subscriptions
			 WHERE account_id = $1
			 ORDER BY updated_at DESC
			 LIMIT 1`,
			accountID,
		).Scan(&s.ID, &s.AccountID, &s.StripeCustomerID, &s.StripeSubscriptionID, &s.PriceID, &s.Status, &s.CurrentPeriodEnd)
		if errors.Is(err, pgx.ErrNoRows) {
			return nil
		}
		if err != nil {
			return fmt.Errorf("read subscription: %w", err)
		}
		subscription = &s
		return nil
	})
	return subscription, err
}

// CreatePortalSession creates a Stripe customer portal session for
// customerID that returns to returnURL. The portal's features (update card,
// receipts, cancel) are set in the Stripe dashboard's portal settings.
func (creator *StripeCheckoutSessionCreator) CreatePortalSession(ctx context.Context, customerID, returnURL string) (string, error) {
	session, err := creator.client.V1BillingPortalSessions.Create(ctx, &stripe.BillingPortalSessionCreateParams{
		Customer:  stripe.String(customerID),
		ReturnURL: stripe.String(returnURL),
	})
	if err != nil {
		return "", fmt.Errorf("create stripe billing portal session: %w", err)
	}
	return session.URL, nil
}

// SubscriptionMembership answers "is this account a paying member?" from
// its current subscription, for the free-use meter (internal/metering).
// Past due still counts: Stripe is retrying the card, and access shouldn't
// flicker off while it does.
type SubscriptionMembership struct{ Reader SubscriptionReader }

// IsMember reports whether accountID has a live subscription.
func (membership SubscriptionMembership) IsMember(ctx context.Context, accountID uuid.UUID) (bool, error) {
	subscription, err := membership.Reader.CurrentSubscription(ctx, accountID.String(), accountID)
	if err != nil || subscription == nil {
		return false, err
	}
	switch subscription.Status {
	case "active", "trialing", "past_due":
		return true, nil
	}
	return false, nil
}
