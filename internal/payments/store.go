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

func (creator *StripeCheckoutSessionCreator) CreateCheckoutSession(ctx context.Context, request CheckoutRequest) (CheckoutSession, error) {
	session, err := creator.client.V1CheckoutSessions.Create(ctx, creator.checkoutParams(request))
	if request.CustomerID != "" && isMissingCustomer(err) {
		return creator.CreateCheckoutSession(ctx, asNewCustomer(request))
	}
	if hasStripeCode(err, stripe.ErrorCodeIdempotencyKeyInUse) {
		return CheckoutSession{}, fmt.Errorf("create stripe checkout session: %w", ErrCheckoutInProgress)
	}
	if err != nil {
		return CheckoutSession{}, fmt.Errorf("create stripe checkout session: %w", err)
	}
	return toCheckoutSession(session), nil
}

func (creator *StripeCheckoutSessionCreator) StartAdTopUp(ctx context.Context, accountID uuid.UUID, amountCents int64, returnBaseURL, idempotencyKey string) (string, error) {
	returnBase := strings.TrimRight(returnBaseURL, "/")
	if returnBase == "" {
		returnBase = creator.baseURL
	}
	params := &stripe.CheckoutSessionCreateParams{
		Params:            stripe.Params{IdempotencyKey: stripe.String(idempotencyKey)},
		Mode:              stripe.String(string(stripe.CheckoutSessionModePayment)),
		ClientReferenceID: stripe.String(accountID.String()),
		Metadata: map[string]string{
			metadataAccountIDKey: accountID.String(),
			metadataKindKey:      adTopUpKind,
		},
		SuccessURL: stripe.String(returnBase + "/ads?topup=success"),
		CancelURL:  stripe.String(returnBase + "/ads"),
		LineItems: []*stripe.CheckoutSessionCreateLineItemParams{{
			Quantity: stripe.Int64(1),
			PriceData: &stripe.CheckoutSessionCreateLineItemPriceDataParams{
				Currency:   stripe.String(string(stripe.CurrencyUSD)),
				UnitAmount: stripe.Int64(amountCents),
				ProductData: &stripe.CheckoutSessionCreateLineItemPriceDataProductDataParams{
					Name: stripe.String("RealTalk ad credit"),
				},
			},
		}},
	}
	session, err := creator.client.V1CheckoutSessions.Create(ctx, params)
	if err != nil {
		return "", fmt.Errorf("create stripe ad top-up session: %w", err)
	}
	return session.URL, nil
}

func (creator *StripeCheckoutSessionCreator) checkoutParams(request CheckoutRequest) *stripe.CheckoutSessionCreateParams {
	returnBase := strings.TrimRight(request.ReturnBaseURL, "/")
	if returnBase == "" {
		returnBase = creator.baseURL
	}

	metadata := map[string]string{
		metadataAccountIDKey: request.AccountID.String(),
		metadataPriceIDKey:   request.PriceID,
	}

	params := &stripe.CheckoutSessionCreateParams{
		Params:            stripe.Params{IdempotencyKey: stripe.String(request.IdempotencyKey)},
		Mode:              stripe.String(string(request.Mode)),
		ClientReferenceID: stripe.String(request.AccountID.String()),
		Metadata:          metadata,
		SuccessURL:        stripe.String(returnBase + "/billing/success?session_id={CHECKOUT_SESSION_ID}"),
		CancelURL:         stripe.String(returnBase + "/billing/cancel"),
		LineItems: []*stripe.CheckoutSessionCreateLineItemParams{
			{Price: stripe.String(request.PriceID), Quantity: stripe.Int64(1)},
		},
	}
	if request.CustomerID != "" {
		params.Customer = stripe.String(request.CustomerID)
	}
	if !request.ExpiresAt.IsZero() {
		params.ExpiresAt = stripe.Int64(request.ExpiresAt.Unix())
	}
	if request.Mode == CheckoutModeSubscription {
		params.SubscriptionData = &stripe.CheckoutSessionCreateSubscriptionDataParams{Metadata: metadata}
	}
	return params
}

func (creator *StripeCheckoutSessionCreator) FetchCheckoutSession(ctx context.Context, sessionID string) (CheckoutSession, error) {
	session, err := creator.client.V1CheckoutSessions.Retrieve(ctx, sessionID, nil)
	if hasStripeCode(err, stripe.ErrorCodeResourceMissing) {
		return CheckoutSession{ID: sessionID, Status: CheckoutSessionExpired}, nil
	}
	if err != nil {
		return CheckoutSession{}, fmt.Errorf("retrieve stripe checkout session: %w", err)
	}
	return toCheckoutSession(session), nil
}

func (creator *StripeCheckoutSessionCreator) ExpireCheckoutSession(ctx context.Context, sessionID string) error {
	if _, err := creator.client.V1CheckoutSessions.Expire(ctx, sessionID, nil); err != nil {
		return fmt.Errorf("expire stripe checkout session: %w", err)
	}
	return nil
}

const (
	customerParam        = "customer"
	newCustomerKeySuffix = "-new-customer"
)

func isMissingCustomer(err error) bool {
	var stripeErr *stripe.Error
	return errors.As(err, &stripeErr) && stripeErr.Code == stripe.ErrorCodeResourceMissing && stripeErr.Param == customerParam
}

func asNewCustomer(request CheckoutRequest) CheckoutRequest {
	request.CustomerID = ""
	request.IdempotencyKey += newCustomerKeySuffix
	return request
}

func hasStripeCode(err error, code stripe.ErrorCode) bool {
	var stripeErr *stripe.Error
	return errors.As(err, &stripeErr) && stripeErr.Code == code
}

func toCheckoutSession(session *stripe.CheckoutSession) CheckoutSession {
	result := CheckoutSession{ID: session.ID, URL: session.URL, Status: CheckoutSessionStatus(session.Status)}
	if session.Subscription != nil {
		result.SubscriptionID = session.Subscription.ID
	}
	return result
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

type PostgresSubscriptionStore struct{ DB *pgxpool.Pool }

func NewPostgresSubscriptionStore(pool *pgxpool.Pool) *PostgresSubscriptionStore {
	return &PostgresSubscriptionStore{DB: pool}
}

func (store *PostgresSubscriptionStore) UpsertSubscription(ctx context.Context, actingUserID string, subscription Subscription) error {
	return db.WithUserTx(ctx, store.DB, actingUserID, func(tx pgx.Tx) error {
		inserted, err := insertSubscription(ctx, tx, subscription)
		if err != nil || inserted {
			return err
		}
		stored, err := scanSubscription(tx.QueryRow(ctx, lockSubscriptionByStripeID, subscription.StripeSubscriptionID))
		if err != nil {
			return err
		}
		if stored == nil {
			return errors.New("subscription belongs to another account")
		}
		merged, changed := mergeSubscription(*stored, subscription)
		if !changed {
			return nil
		}
		return updateSubscription(ctx, tx, merged)
	})
}

func insertSubscription(ctx context.Context, tx pgx.Tx, subscription Subscription) (bool, error) {
	tag, err := tx.Exec(
		ctx,
		`INSERT INTO app.subscriptions
			(id, account_id, stripe_customer_id, stripe_subscription_id, price_id, status, current_period_end,
			 cancel_at_period_end, cancel_at, state_event_at)
		 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
		 ON CONFLICT (stripe_subscription_id) DO NOTHING`,
		subscription.ID,
		subscription.AccountID,
		subscription.StripeCustomerID,
		subscription.StripeSubscriptionID,
		subscription.PriceID,
		subscription.Status,
		subscription.CurrentPeriodEnd,
		subscription.CancelAtPeriodEnd,
		subscription.CancelAt,
		subscription.EventAt,
	)
	if err != nil {
		return false, fmt.Errorf("insert subscription: %w", err)
	}
	return tag.RowsAffected() == 1, nil
}

func updateSubscription(ctx context.Context, tx pgx.Tx, subscription Subscription) error {
	if _, err := tx.Exec(
		ctx,
		`UPDATE app.subscriptions SET
			price_id = $2,
			status = $3,
			current_period_end = $4,
			cancel_at_period_end = $5,
			cancel_at = $6,
			state_event_at = $7,
			updated_at = now()
		 WHERE id = $1`,
		subscription.ID,
		subscription.PriceID,
		subscription.Status,
		subscription.CurrentPeriodEnd,
		subscription.CancelAtPeriodEnd,
		subscription.CancelAt,
		subscription.EventAt,
	); err != nil {
		return fmt.Errorf("update subscription: %w", err)
	}
	return nil
}

func (store *PostgresSubscriptionStore) FindSubscription(ctx context.Context, actingUserID string, stripeSubscriptionID string) (*Subscription, error) {
	var subscription *Subscription
	err := db.WithUserTx(ctx, store.DB, actingUserID, func(tx pgx.Tx) error {
		var err error
		subscription, err = scanSubscription(tx.QueryRow(ctx, selectSubscriptionByStripeID, stripeSubscriptionID))
		return err
	})
	return subscription, err
}

const selectSubscriptionByStripeID = `SELECT id, account_id, stripe_customer_id, stripe_subscription_id, price_id, status, current_period_end,
		cancel_at_period_end, cancel_at, state_event_at
	 FROM app.subscriptions
	 WHERE stripe_subscription_id = $1`

const lockSubscriptionByStripeID = selectSubscriptionByStripeID + ` FOR UPDATE`

func scanSubscription(row pgx.Row) (*Subscription, error) {
	var s Subscription
	err := row.Scan(&s.ID, &s.AccountID, &s.StripeCustomerID, &s.StripeSubscriptionID, &s.PriceID, &s.Status, &s.CurrentPeriodEnd,
		&s.CancelAtPeriodEnd, &s.CancelAt, &s.EventAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, fmt.Errorf("read subscription: %w", err)
	}
	return &s, nil
}

func (store *PostgresSubscriptionStore) ReservePendingCheckout(ctx context.Context, actingUserID string, proposed PendingCheckout) (PendingCheckout, error) {
	var pending PendingCheckout
	err := db.WithUserTx(ctx, store.DB, actingUserID, func(tx pgx.Tx) error {
		if _, err := tx.Exec(
			ctx,
			`INSERT INTO app.pending_checkouts (account_id, attempt_id, price_id, stripe_customer_id, return_base_url, expires_at)
			 VALUES ($1, $2, $3, NULLIF($4, ''), NULLIF($5, ''), $6)
			 ON CONFLICT (account_id) DO NOTHING`,
			proposed.AccountID,
			proposed.AttemptID,
			proposed.PriceID,
			proposed.CustomerID,
			proposed.ReturnBaseURL,
			proposed.ExpiresAt,
		); err != nil {
			return fmt.Errorf("insert pending checkout: %w", err)
		}
		err := tx.QueryRow(
			ctx,
			`SELECT account_id, attempt_id, price_id, COALESCE(stripe_customer_id, ''), COALESCE(return_base_url, ''),
				COALESCE(stripe_session_id, ''), expires_at
			 FROM app.pending_checkouts
			 WHERE account_id = $1`,
			proposed.AccountID,
		).Scan(&pending.AccountID, &pending.AttemptID, &pending.PriceID, &pending.CustomerID, &pending.ReturnBaseURL,
			&pending.SessionID, &pending.ExpiresAt)
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrCheckoutInProgress
		}
		if err != nil {
			return fmt.Errorf("read pending checkout: %w", err)
		}
		return nil
	})
	return pending, err
}

func (store *PostgresSubscriptionStore) ReplacePendingCheckout(ctx context.Context, actingUserID string, staleAttemptID uuid.UUID, next PendingCheckout) (bool, error) {
	return store.changeOnePendingCheckout(ctx, actingUserID, "replace pending checkout",
		`UPDATE app.pending_checkouts SET
			attempt_id = $3,
			price_id = $4,
			stripe_customer_id = NULLIF($5, ''),
			return_base_url = NULLIF($6, ''),
			stripe_session_id = NULL,
			expires_at = $7
		 WHERE account_id = $1 AND attempt_id = $2`,
		next.AccountID, staleAttemptID, next.AttemptID, next.PriceID, next.CustomerID, next.ReturnBaseURL, next.ExpiresAt)
}

func (store *PostgresSubscriptionStore) SaveCheckoutSession(ctx context.Context, actingUserID string, accountID, attemptID uuid.UUID, sessionID string) (bool, error) {
	return store.changeOnePendingCheckout(ctx, actingUserID, "save checkout session",
		`UPDATE app.pending_checkouts SET stripe_session_id = $3
		 WHERE account_id = $1 AND attempt_id = $2`,
		accountID, attemptID, sessionID)
}

func (store *PostgresSubscriptionStore) ReleasePendingCheckout(ctx context.Context, actingUserID string, accountID, attemptID uuid.UUID) error {
	_, err := store.changeOnePendingCheckout(ctx, actingUserID, "release pending checkout",
		`DELETE FROM app.pending_checkouts
		 WHERE account_id = $1 AND attempt_id = $2 AND stripe_session_id IS NULL`,
		accountID, attemptID)
	return err
}

func (store *PostgresSubscriptionStore) changeOnePendingCheckout(ctx context.Context, actingUserID, action, statement string, arguments ...any) (bool, error) {
	changed := false
	err := db.WithUserTx(ctx, store.DB, actingUserID, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, statement, arguments...)
		if err != nil {
			return fmt.Errorf("%s: %w", action, err)
		}
		changed = tag.RowsAffected() == 1
		return nil
	})
	return changed, err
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
