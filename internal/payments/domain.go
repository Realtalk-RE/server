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

type SubscriptionStatus string

const (
	SubscriptionStatusActive            SubscriptionStatus = "active"
	SubscriptionStatusTrialing          SubscriptionStatus = "trialing"
	SubscriptionStatusPastDue           SubscriptionStatus = "past_due"
	SubscriptionStatusUnpaid            SubscriptionStatus = "unpaid"
	SubscriptionStatusPaused            SubscriptionStatus = "paused"
	SubscriptionStatusIncomplete        SubscriptionStatus = "incomplete"
	SubscriptionStatusIncompleteExpired SubscriptionStatus = "incomplete_expired"
	SubscriptionStatusCanceled          SubscriptionStatus = "canceled"
)

var terminalSubscriptionStatuses = []SubscriptionStatus{
	SubscriptionStatusCanceled,
	SubscriptionStatusIncompleteExpired,
}

func grantsMembership(status SubscriptionStatus) bool {
	switch status {
	case SubscriptionStatusActive, SubscriptionStatusTrialing, SubscriptionStatusPastDue:
		return true
	}
	return false
}

var subscriptionStatusPreference = []SubscriptionStatus{
	SubscriptionStatusActive,
	SubscriptionStatusTrialing,
	SubscriptionStatusPastDue,
	SubscriptionStatusUnpaid,
	SubscriptionStatusPaused,
	SubscriptionStatusIncomplete,
}

var subscriptionStatusProgress = []SubscriptionStatus{
	SubscriptionStatusIncomplete,
	SubscriptionStatusTrialing,
	SubscriptionStatusActive,
	SubscriptionStatusPastDue,
	SubscriptionStatusPaused,
	SubscriptionStatusUnpaid,
	SubscriptionStatusIncompleteExpired,
	SubscriptionStatusCanceled,
}

type Subscription struct {
	ID                   uuid.UUID
	AccountID            uuid.UUID
	StripeCustomerID     string
	StripeSubscriptionID string
	PriceID              string
	Status               SubscriptionStatus
	CurrentPeriodEnd     *time.Time
	CancelAtPeriodEnd    bool
	CancelAt             *time.Time
	EventAt              *time.Time
}

// Purchase tracks a one-time Stripe Checkout payment for an account.
type Purchase struct {
	ID                      uuid.UUID
	AccountID               uuid.UUID
	StripeCheckoutSessionID string
	PriceID                 string
	Status                  string
}

type SubscriptionStore interface {
	SubscriptionReader
	PendingCheckoutStore
	UpsertSubscription(ctx context.Context, actingUserID string, subscription Subscription) error
	FindSubscription(ctx context.Context, actingUserID string, stripeSubscriptionID string) (*Subscription, error)
}

type PendingCheckout struct {
	AccountID     uuid.UUID
	AttemptID     uuid.UUID
	PriceID       string
	CustomerID    string
	ReturnBaseURL string
	SessionID     string
	ExpiresAt     time.Time
}

type PendingCheckoutStore interface {
	ReservePendingCheckout(ctx context.Context, actingUserID string, proposed PendingCheckout) (PendingCheckout, error)
	ReplacePendingCheckout(ctx context.Context, actingUserID string, staleAttemptID uuid.UUID, next PendingCheckout) (bool, error)
	SaveCheckoutSession(ctx context.Context, actingUserID string, accountID, attemptID uuid.UUID, sessionID string) (bool, error)
	ReleasePendingCheckout(ctx context.Context, actingUserID string, accountID, attemptID uuid.UUID) error
}

// PurchaseStore persists one-time purchase state.
type PurchaseStore interface {
	UpsertPurchase(ctx context.Context, actingUserID string, purchase Purchase) error
}

type CheckoutRequest struct {
	AccountID      uuid.UUID
	PriceID        string
	Mode           CheckoutMode
	CustomerID     string
	IdempotencyKey string
	ReturnBaseURL  string
	ExpiresAt      time.Time
}

type CheckoutSessionStatus string

const (
	CheckoutSessionOpen     CheckoutSessionStatus = "open"
	CheckoutSessionComplete CheckoutSessionStatus = "complete"
	CheckoutSessionExpired  CheckoutSessionStatus = "expired"
)

type CheckoutSession struct {
	ID             string
	URL            string
	Status         CheckoutSessionStatus
	SubscriptionID string
}

type CheckoutSessionCreator interface {
	CreateCheckoutSession(ctx context.Context, request CheckoutRequest) (CheckoutSession, error)
	FetchCheckoutSession(ctx context.Context, sessionID string) (CheckoutSession, error)
	ExpireCheckoutSession(ctx context.Context, sessionID string) error
}

type WebhookEvent struct {
	Type      string
	Raw       []byte
	CreatedAt time.Time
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

type AdTopUpCreditor interface {
	CreditTopUp(ctx context.Context, accountID uuid.UUID, stripeSessionID string, amountCents int64) error
}
