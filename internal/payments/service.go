package payments

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"time"

	"github.com/google/uuid"
	stripe "github.com/stripe/stripe-go/v84"
)

// ErrInvalidCheckout is returned when a checkout session request fails
// validation.
var ErrInvalidCheckout = errors.New("invalid checkout request")

// metadataAccountIDKey is the Stripe metadata key CreateCheckoutSession
// stamps onto both the Checkout Session and, in subscription mode, the
// Subscription it creates. Reading it back out of a webhook payload is how
// HandleWebhookEvent recovers the account a Stripe object belongs to,
// without a separate Stripe-customer-to-account lookup table.
const metadataAccountIDKey = "account_id"

// metadataPriceIDKey is the Stripe metadata key CreateCheckoutSession
// stamps the requested Price ID under, so a webhook handler never has to
// fetch line items back from Stripe to learn what was purchased.
const metadataPriceIDKey = "price_id"

// PaymentService owns the payment use cases: starting a checkout and
// reconciling local billing state from Stripe's webhook events.
type PaymentService struct {
	checkout      CheckoutSessionCreator
	prices        PriceFetcher
	subscriptions SubscriptionStore
	purchases     PurchaseStore
	email         EmailSender
	newID         func() uuid.UUID
	membership    MembershipPricing
}

// NewPaymentService returns a payment service backed by the given
// capabilities. email may be nil, in which case payment confirmation emails
// are skipped. membership, if either field is set, both allowlists
// CreateCheckoutSession's subscription-mode price IDs to those two and
// backs MembershipPrices; left zero-valued, any subscription price ID is
// accepted and MembershipPrices returns an empty result.
func NewPaymentService(
	checkout CheckoutSessionCreator,
	prices PriceFetcher,
	subscriptions SubscriptionStore,
	purchases PurchaseStore,
	email EmailSender,
	membership MembershipPricing,
) *PaymentService {
	return &PaymentService{
		checkout:      checkout,
		prices:        prices,
		subscriptions: subscriptions,
		purchases:     purchases,
		email:         email,
		newID:         uuid.New,
		membership:    membership,
	}
}

// CreateCheckoutSession starts a Stripe Checkout Session for priceID in mode
// and returns the URL the client should redirect to. idempotencyKey, if the
// caller supplied one (normally from an Idempotency-Key request header),
// makes a client's retry of the same request return the original session
// instead of creating a second one; an empty key gets one generated so a
// network-level retry inside the Stripe SDK's own client is still safe.
// returnBaseURL is the site origin the checkout's success and cancel links
// return to (the web origin the user started from); empty falls back to the
// configured BASE_URL.
func (service *PaymentService) CreateCheckoutSession(
	ctx context.Context,
	accountID uuid.UUID,
	priceID string,
	mode CheckoutMode,
	idempotencyKey string,
	returnBaseURL string,
) (string, error) {
	if priceID == "" {
		return "", fmt.Errorf("%w: price_id is required", ErrInvalidCheckout)
	}
	if mode != CheckoutModePayment && mode != CheckoutModeSubscription {
		return "", fmt.Errorf("%w: mode must be %q or %q", ErrInvalidCheckout, CheckoutModePayment, CheckoutModeSubscription)
	}
	if mode == CheckoutModeSubscription && service.hasMembershipAllowlist() {
		if priceID != service.membership.MonthlyPriceID && priceID != service.membership.YearlyPriceID {
			return "", fmt.Errorf("%w: price_id is not an offered subscription price", ErrInvalidCheckout)
		}
	}
	if idempotencyKey == "" {
		idempotencyKey = service.newID().String()
	}

	return service.checkout.CreateCheckoutSession(ctx, accountID, priceID, mode, idempotencyKey, returnBaseURL)
}

func (service *PaymentService) hasMembershipAllowlist() bool {
	return service.membership.MonthlyPriceID != "" || service.membership.YearlyPriceID != ""
}

// MembershipPrices returns the live Stripe price for each configured
// membership interval, fetched from Stripe rather than cached so the amount
// shown to a user can never drift from what Stripe will actually charge.
func (service *PaymentService) MembershipPrices(ctx context.Context) (MembershipPrices, error) {
	var result MembershipPrices

	if service.membership.MonthlyPriceID != "" {
		price, err := service.prices.FetchPrice(ctx, service.membership.MonthlyPriceID)
		if err != nil {
			return MembershipPrices{}, fmt.Errorf("fetch monthly membership price: %w", err)
		}
		result.Monthly = &price
	}
	if service.membership.YearlyPriceID != "" {
		price, err := service.prices.FetchPrice(ctx, service.membership.YearlyPriceID)
		if err != nil {
			return MembershipPrices{}, fmt.Errorf("fetch yearly membership price: %w", err)
		}
		result.Yearly = &price
	}

	return result, nil
}

// HandleWebhookEvent reconciles local billing state from a verified Stripe
// webhook event. Event types this function doesn't switch on are ignored:
// a Stripe webhook endpoint commonly receives more event types than any one
// consumer needs to act on.
func (service *PaymentService) HandleWebhookEvent(ctx context.Context, event WebhookEvent) error {
	switch event.Type {
	case "checkout.session.completed":
		return service.handleCheckoutCompleted(ctx, event.Raw)
	case "customer.subscription.updated", "customer.subscription.deleted":
		return service.handleSubscriptionChanged(ctx, event.Raw)
	default:
		slog.Debug("Ignoring unhandled Stripe webhook event", "type", event.Type)
		return nil
	}
}

func (service *PaymentService) handleCheckoutCompleted(ctx context.Context, raw []byte) error {
	var session stripe.CheckoutSession
	if err := json.Unmarshal(raw, &session); err != nil {
		return fmt.Errorf("decode checkout session: %w", err)
	}

	accountID, err := accountIDFromMetadata(session.Metadata)
	if err != nil {
		return fmt.Errorf("checkout session completed: %w", err)
	}
	priceID := session.Metadata[metadataPriceIDKey]

	switch session.Mode {
	case stripe.CheckoutSessionModeSubscription:
		if session.Subscription == nil || session.Customer == nil {
			return errors.New("subscription checkout session is missing subscription or customer")
		}
		err = service.subscriptions.UpsertSubscription(ctx, accountID.String(), Subscription{
			ID:                   service.newID(),
			AccountID:            accountID,
			StripeCustomerID:     session.Customer.ID,
			StripeSubscriptionID: session.Subscription.ID,
			PriceID:              priceID,
			Status:               string(stripe.SubscriptionStatusActive),
		})
	default:
		err = service.purchases.UpsertPurchase(ctx, accountID.String(), Purchase{
			ID:                      service.newID(),
			AccountID:               accountID,
			StripeCheckoutSessionID: session.ID,
			PriceID:                 priceID,
			Status:                  string(session.PaymentStatus),
		})
	}
	if err != nil {
		return fmt.Errorf("persist checkout completion: %w", err)
	}

	service.sendConfirmationEmail(ctx, session.CustomerDetails)
	return nil
}

func (service *PaymentService) handleSubscriptionChanged(ctx context.Context, raw []byte) error {
	var subscription stripe.Subscription
	if err := json.Unmarshal(raw, &subscription); err != nil {
		return fmt.Errorf("decode subscription: %w", err)
	}

	accountID, err := accountIDFromMetadata(subscription.Metadata)
	if err != nil {
		return fmt.Errorf("subscription changed: %w", err)
	}
	if subscription.Customer == nil {
		return errors.New("subscription is missing its customer")
	}

	var currentPeriodEnd *time.Time
	if len(subscription.Items.Data) > 0 {
		end := time.Unix(subscription.Items.Data[0].CurrentPeriodEnd, 0).UTC()
		currentPeriodEnd = &end
	}

	err = service.subscriptions.UpsertSubscription(ctx, accountID.String(), Subscription{
		ID:                   service.newID(),
		AccountID:            accountID,
		StripeCustomerID:     subscription.Customer.ID,
		StripeSubscriptionID: subscription.ID,
		PriceID:              subscription.Metadata[metadataPriceIDKey],
		Status:               string(subscription.Status),
		CurrentPeriodEnd:     currentPeriodEnd,
	})
	if err != nil {
		return fmt.Errorf("persist subscription change: %w", err)
	}
	return nil
}

// sendConfirmationEmail emails the customer a plain confirmation once a
// checkout completes. Failures are logged rather than returned: the
// customer's payment already succeeded and is already persisted, so a mail
// outage must not turn into a webhook retry loop.
func (service *PaymentService) sendConfirmationEmail(ctx context.Context, customer *stripe.CheckoutSessionCustomerDetails) {
	if service.email == nil || customer == nil || customer.Email == "" {
		return
	}
	if err := service.email.SendEmail(ctx, customer.Email, "Payment received", "<p>Thanks - your payment was received.</p>"); err != nil {
		slog.Error("Send payment confirmation email", "error", err)
	}
}

func accountIDFromMetadata(metadata map[string]string) (uuid.UUID, error) {
	accountID, err := uuid.Parse(metadata[metadataAccountIDKey])
	if err != nil {
		return uuid.Nil, fmt.Errorf("missing or invalid %q metadata: %w", metadataAccountIDKey, err)
	}
	return accountID, nil
}
