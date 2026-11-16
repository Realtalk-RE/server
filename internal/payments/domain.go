package payments

import (
	"context"
	"time"

	"github.com/google/uuid"
)

// T Y P E S --------------------------------------- //

// CheckoutMode selects whether a Checkout Session collects a one-time
// payment or starts a recurring subscription.
type CheckoutMode string

const (
	CheckoutModePayment      CheckoutMode = "payment"
	CheckoutModeSubscription CheckoutMode = "subscription"
)

// Subscription tracks the billing state of a recurring Stripe subscription
// for an account. PriceID is a Stripe Price ID rather than an internal tier
// name, since the product's tiers and prices are configured in Stripe, not
// hardcoded here.
type Subscription struct {
	ID                   uuid.UUID
	AccountID            uuid.UUID
	StripeCustomerID     string
	StripeSubscriptionID string
	PriceID              string
	Status               string
	CurrentPeriodEnd     *time.Time
}

// Purchase tracks a one-time Stripe Checkout payment for an account.
type Purchase struct {
	ID                      uuid.UUID
	AccountID               uuid.UUID
	StripeCheckoutSessionID string
	PriceID                 string
	Status                  string
}

// SubscriptionStore persists subscription billing state.
type SubscriptionStore interface {
	UpsertSubscription(ctx context.Context, actingUserID string, subscription Subscription) error
}

// PurchaseStore persists one-time purchase state.
type PurchaseStore interface {
	UpsertPurchase(ctx context.Context, actingUserID string, purchase Purchase) error
}

// CheckoutSessionCreator creates a hosted Stripe Checkout Session and
// returns its redirect URL. returnBaseURL is the origin Stripe's success
// and cancel (back) links send the browser to; empty means the configured
// BASE_URL. Its Stripe-backed implementation lives in
// store.go, named StripeCheckoutSessionCreator for symmetry with the
// Postgres*Store naming convention.
type CheckoutSessionCreator interface {
	CreateCheckoutSession(ctx context.Context, accountID uuid.UUID, priceID string, mode CheckoutMode, idempotencyKey string, returnBaseURL string) (string, error)
}

// WebhookEvent is the subset of a verified Stripe webhook event the service
// needs. Verifying and parsing the raw request body into one happens at the
// HTTP boundary (http.go), using the signature verification in store.go.
type WebhookEvent struct {
	Type string
	Raw  []byte
}

// MembershipPricing is the pair of Stripe Price IDs for a product's
// recurring membership, if it has one. Both fields are optional: a
// deployment with no fixed subscription offer (or this same server copied
// into a product with a different billing model) leaves them empty, and
// CreateCheckoutSession accepts any subscription price ID instead of
// enforcing an allowlist.
type MembershipPricing struct {
	MonthlyPriceID string
	YearlyPriceID  string
}

// Price is the display-relevant subset of a Stripe Price, fetched live
// rather than hardcoded so the amount shown to a user can never drift from
// what Stripe will actually charge.
type Price struct {
	ID         string
	UnitAmount int64
	Currency   string
	// Interval is "month" or "year" for a recurring price, empty for a
	// one-time price.
	Interval string
}

// MembershipPrices is the live pricing for a product's membership. Either
// field is nil if that interval isn't configured (MembershipPricing left it
// empty).
type MembershipPrices struct {
	Monthly *Price
	Yearly  *Price
}

// PriceFetcher retrieves a Stripe Price by ID.
type PriceFetcher interface {
	FetchPrice(ctx context.Context, priceID string) (Price, error)
}

// EmailSender sends a transactional email. internal/notifications
// implements this; PaymentService depends only on the capability, never on
// mail infrastructure directly.
type EmailSender interface {
	SendEmail(ctx context.Context, to, subject, htmlBody string) error
}
