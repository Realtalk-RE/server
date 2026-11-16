package payments

import (
	"context"
	"errors"
	"fmt"
	"os"
	"strings"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
	stripe "github.com/stripe/stripe-go/v84"
)

// Config holds the settings needed to talk to Stripe.
type Config struct {
	SecretKey     string
	WebhookSecret string
	BaseURL       string

	// MembershipMonthlyPriceID and MembershipYearlyPriceID are the Stripe
	// Price IDs for the product's recurring membership, if it has one.
	// Both are optional: a deployment with no fixed subscription offer (or
	// this same server copied into another product) simply leaves them
	// unset, and CreateCheckoutSession accepts any subscription price ID
	// instead of enforcing an allowlist.
	MembershipMonthlyPriceID string
	MembershipYearlyPriceID  string
}

// ConfigFromEnv builds a Config from environment variables.
func ConfigFromEnv() (Config, error) {
	return configFromLookup(os.Getenv)
}

func configFromLookup(lookup func(string) string) (Config, error) {
	secretKey := strings.TrimSpace(lookup("STRIPE_SECRET_KEY"))
	if secretKey == "" {
		return Config{}, errors.New("STRIPE_SECRET_KEY is required")
	}
	webhookSecret := strings.TrimSpace(lookup("STRIPE_WEBHOOK_SECRET"))
	if webhookSecret == "" {
		return Config{}, errors.New("STRIPE_WEBHOOK_SECRET is required")
	}
	baseURL := strings.TrimRight(strings.TrimSpace(lookup("BASE_URL")), "/")
	if baseURL == "" {
		return Config{}, errors.New("BASE_URL is required")
	}
	return Config{
		SecretKey:                secretKey,
		WebhookSecret:            webhookSecret,
		BaseURL:                  baseURL,
		MembershipMonthlyPriceID: strings.TrimSpace(lookup("STRIPE_PRICE_ID_MONTHLY")),
		MembershipYearlyPriceID:  strings.TrimSpace(lookup("STRIPE_PRICE_ID_YEARLY")),
	}, nil
}

// StripeCheckoutSessionCreator creates Stripe Checkout Sessions. It stamps
// the requesting account's ID onto both the session and, for subscriptions,
// the Subscription Stripe creates, so a webhook later can recover which
// account the event belongs to without a separate lookup table.
type StripeCheckoutSessionCreator struct {
	client  *stripe.Client
	baseURL string
}

// NewStripeCheckoutSessionCreator returns a checkout session creator backed
// by cfg.
func NewStripeCheckoutSessionCreator(cfg Config) *StripeCheckoutSessionCreator {
	return &StripeCheckoutSessionCreator{client: stripe.NewClient(cfg.SecretKey), baseURL: cfg.BaseURL}
}

// CreateCheckoutSession creates a hosted Checkout Session for priceID in
// mode and returns its redirect URL. idempotencyKey is sent as Stripe's
// Idempotency-Key header, so retrying this call (by us, on a network error,
// or by the caller) returns the original session instead of charging twice.
func (creator *StripeCheckoutSessionCreator) CreateCheckoutSession(
	ctx context.Context,
	accountID uuid.UUID,
	priceID string,
	mode CheckoutMode,
	idempotencyKey string,
	returnBaseURL string,
) (string, error) {
	returnBase := strings.TrimRight(returnBaseURL, "/")
	if returnBase == "" {
		returnBase = creator.baseURL
	}

	metadata := map[string]string{
		metadataAccountIDKey: accountID.String(),
		metadataPriceIDKey:   priceID,
	}

	params := &stripe.CheckoutSessionCreateParams{
		Params:            stripe.Params{IdempotencyKey: stripe.String(idempotencyKey)},
		Mode:              stripe.String(string(mode)),
		ClientReferenceID: stripe.String(accountID.String()),
		Metadata:          metadata,
		SuccessURL:        stripe.String(returnBase + "/billing/success?session_id={CHECKOUT_SESSION_ID}"),
		CancelURL:         stripe.String(returnBase + "/billing/cancel"),
		LineItems: []*stripe.CheckoutSessionCreateLineItemParams{
			{Price: stripe.String(priceID), Quantity: stripe.Int64(1)},
		},
	}
	if mode == CheckoutModeSubscription {
		params.SubscriptionData = &stripe.CheckoutSessionCreateSubscriptionDataParams{Metadata: metadata}
	}

	session, err := creator.client.V1CheckoutSessions.Create(ctx, params)
	if err != nil {
		return "", fmt.Errorf("create stripe checkout session: %w", err)
	}
	return session.URL, nil
}

// FetchPrice retrieves priceID from Stripe and returns its display-relevant
// fields.
func (creator *StripeCheckoutSessionCreator) FetchPrice(ctx context.Context, priceID string) (Price, error) {
	price, err := creator.client.V1Prices.Retrieve(ctx, priceID, nil)
	if err != nil {
		return Price{}, fmt.Errorf("retrieve stripe price %q: %w", priceID, err)
	}

	result := Price{ID: price.ID, UnitAmount: price.UnitAmount, Currency: string(price.Currency)}
	if price.Recurring != nil {
		result.Interval = string(price.Recurring.Interval)
	}
	return result, nil
}

// PostgresSubscriptionStore persists rows in app.subscriptions.
type PostgresSubscriptionStore struct{ DB *pgxpool.Pool }

// NewPostgresSubscriptionStore returns a subscription store backed by pool.
func NewPostgresSubscriptionStore(pool *pgxpool.Pool) *PostgresSubscriptionStore {
	return &PostgresSubscriptionStore{DB: pool}
}

// UpsertSubscription inserts or updates the subscription row for
// subscription.AccountID, keyed on the Stripe subscription ID.
func (store *PostgresSubscriptionStore) UpsertSubscription(ctx context.Context, actingUserID string, subscription Subscription) error {
	return db.WithUserTx(ctx, store.DB, actingUserID, func(tx pgx.Tx) error {
		if _, err := tx.Exec(
			ctx,
			`INSERT INTO app.subscriptions
				(id, account_id, stripe_customer_id, stripe_subscription_id, price_id, status, current_period_end)
			 VALUES ($1, $2, $3, $4, $5, $6, $7)
			 ON CONFLICT (stripe_subscription_id) DO UPDATE SET
				price_id = EXCLUDED.price_id,
				status = EXCLUDED.status,
				current_period_end = COALESCE(EXCLUDED.current_period_end, app.subscriptions.current_period_end),
				updated_at = now()`,
			subscription.ID,
			subscription.AccountID,
			subscription.StripeCustomerID,
			subscription.StripeSubscriptionID,
			subscription.PriceID,
			subscription.Status,
			subscription.CurrentPeriodEnd,
		); err != nil {
			return fmt.Errorf("upsert subscription: %w", err)
		}
		return nil
	})
}

// PostgresPurchaseStore persists rows in app.purchases.
type PostgresPurchaseStore struct{ DB *pgxpool.Pool }

// NewPostgresPurchaseStore returns a purchase store backed by pool.
func NewPostgresPurchaseStore(pool *pgxpool.Pool) *PostgresPurchaseStore {
	return &PostgresPurchaseStore{DB: pool}
}

// UpsertPurchase inserts or updates the purchase row for purchase's Stripe
// Checkout Session.
func (store *PostgresPurchaseStore) UpsertPurchase(ctx context.Context, actingUserID string, purchase Purchase) error {
	return db.WithUserTx(ctx, store.DB, actingUserID, func(tx pgx.Tx) error {
		if _, err := tx.Exec(
			ctx,
			`INSERT INTO app.purchases (id, account_id, stripe_checkout_session_id, price_id, status)
			 VALUES ($1, $2, $3, $4, $5)
			 ON CONFLICT (stripe_checkout_session_id) DO UPDATE SET status = EXCLUDED.status`,
			purchase.ID,
			purchase.AccountID,
			purchase.StripeCheckoutSessionID,
			purchase.PriceID,
			purchase.Status,
		); err != nil {
			return fmt.Errorf("upsert purchase: %w", err)
		}
		return nil
	})
}
