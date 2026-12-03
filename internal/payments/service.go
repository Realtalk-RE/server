package payments

import (
	"cmp"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"slices"
	"time"

	"github.com/google/uuid"
	stripe "github.com/stripe/stripe-go/v84"
)

// ErrInvalidCheckout is returned when a checkout session request fails
// validation.
var ErrInvalidCheckout = errors.New("invalid checkout request")

var ErrAlreadySubscribed = errors.New("account already has a subscription")

var ErrSubscriptionNeedsAttention = fmt.Errorf("%w that needs attention", ErrAlreadySubscribed)

var ErrCheckoutInProgress = errors.New("a checkout is already in progress")

const metadataAccountIDKey = "account_id"

const metadataPriceIDKey = "price_id"

const (
	metadataKindKey = "kind"
	adTopUpKind     = "ad_topup"
)

const (
	checkoutLifetime         = time.Hour
	minimumCheckoutRemaining = 31 * time.Minute
	checkoutKeyPrefix        = "checkout-"
)

type PaymentService struct {
	checkout      CheckoutSessionCreator
	prices        PriceFetcher
	subscriptions SubscriptionStore
	purchases     PurchaseStore
	email         EmailSender
	newID         func() uuid.UUID
	now           func() time.Time
	membership    MembershipPricing
	adTopUps      AdTopUpCreditor
}

func (service *PaymentService) WithAdTopUps(creditor AdTopUpCreditor) *PaymentService {
	service.adTopUps = creditor
	return service
}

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
		now:           time.Now,
		membership:    membership,
	}
}

func (service *PaymentService) CreateCheckoutSession(
	ctx context.Context,
	accountID uuid.UUID,
	priceID string,
	mode CheckoutMode,
	idempotencyKey string,
	returnBaseURL string,
) (string, error) {
	if err := service.validateCheckoutInput(priceID, mode); err != nil {
		return "", err
	}
	current, err := service.subscriptions.CurrentSubscription(ctx, accountID.String(), accountID)
	if err != nil {
		return "", fmt.Errorf("read subscription before checkout: %w", err)
	}
	request := CheckoutRequest{
		AccountID:      accountID,
		PriceID:        priceID,
		Mode:           mode,
		CustomerID:     storedCustomerID(current),
		IdempotencyKey: idempotencyKey,
		ReturnBaseURL:  returnBaseURL,
	}
	if mode == CheckoutModePayment {
		return service.startPaymentCheckout(ctx, request)
	}
	if current != nil && !isTerminalStatus(current.Status) {
		return "", refusalFor(current.Status)
	}
	return service.startSubscriptionCheckout(ctx, request)
}

func (service *PaymentService) validateCheckoutInput(priceID string, mode CheckoutMode) error {
	if priceID == "" {
		return fmt.Errorf("%w: price_id is required", ErrInvalidCheckout)
	}
	if mode != CheckoutModePayment && mode != CheckoutModeSubscription {
		return fmt.Errorf("%w: mode must be %q or %q", ErrInvalidCheckout, CheckoutModePayment, CheckoutModeSubscription)
	}
	if mode == CheckoutModeSubscription && service.hasMembershipAllowlist() {
		if priceID != service.membership.MonthlyPriceID && priceID != service.membership.YearlyPriceID {
			return fmt.Errorf("%w: price_id is not an offered subscription price", ErrInvalidCheckout)
		}
	}
	return nil
}

func refusalFor(status SubscriptionStatus) error {
	if grantsMembership(status) {
		return ErrAlreadySubscribed
	}
	return ErrSubscriptionNeedsAttention
}

func storedCustomerID(subscription *Subscription) string {
	if subscription == nil {
		return ""
	}
	return subscription.StripeCustomerID
}

func (service *PaymentService) startPaymentCheckout(ctx context.Context, request CheckoutRequest) (string, error) {
	if request.IdempotencyKey == "" {
		request.IdempotencyKey = service.newID().String()
	}
	session, err := service.checkout.CreateCheckoutSession(ctx, request)
	if err != nil {
		return "", err
	}
	return session.URL, nil
}

func (service *PaymentService) startSubscriptionCheckout(ctx context.Context, request CheckoutRequest) (string, error) {
	proposed := PendingCheckout{
		AccountID:     request.AccountID,
		AttemptID:     service.newID(),
		PriceID:       request.PriceID,
		CustomerID:    request.CustomerID,
		ReturnBaseURL: request.ReturnBaseURL,
		ExpiresAt:     service.now().Add(checkoutLifetime).Truncate(time.Second).UTC(),
	}
	pending, err := service.subscriptions.ReservePendingCheckout(ctx, request.AccountID.String(), proposed)
	if err != nil {
		return "", fmt.Errorf("reserve checkout: %w", err)
	}
	switch {
	case pending.AttemptID == proposed.AttemptID:
		return service.openCheckout(ctx, proposed)
	case pending.SessionID != "":
		return service.resumeCheckout(ctx, pending, proposed)
	case !service.canStillCreate(pending):
		return service.replaceCheckout(ctx, pending, proposed)
	case sameCheckout(pending, proposed):
		return service.openCheckout(ctx, pending)
	default:
		return "", ErrCheckoutInProgress
	}
}

func (service *PaymentService) canStillCreate(pending PendingCheckout) bool {
	return pending.ExpiresAt.Sub(service.now()) >= minimumCheckoutRemaining
}

func sameCheckout(a, b PendingCheckout) bool {
	return a.PriceID == b.PriceID && a.CustomerID == b.CustomerID && a.ReturnBaseURL == b.ReturnBaseURL
}

func (service *PaymentService) resumeCheckout(ctx context.Context, pending, proposed PendingCheckout) (string, error) {
	session, err := service.checkout.FetchCheckoutSession(ctx, pending.SessionID)
	if err != nil {
		return "", fmt.Errorf("read earlier checkout session: %w", err)
	}
	switch session.Status {
	case CheckoutSessionOpen:
		if sameCheckout(pending, proposed) {
			return session.URL, nil
		}
		if err := service.expireReplacedCheckout(ctx, session.ID); err != nil {
			return "", err
		}
	case CheckoutSessionComplete:
		ended, err := service.subscriptionEnded(ctx, pending.AccountID, session.SubscriptionID)
		if err != nil {
			return "", err
		}
		if !ended {
			return "", ErrAlreadySubscribed
		}
	case CheckoutSessionExpired:
	default:
		return "", fmt.Errorf("earlier checkout session has unknown status %q", session.Status)
	}
	return service.replaceCheckout(ctx, pending, proposed)
}

func (service *PaymentService) expireReplacedCheckout(ctx context.Context, sessionID string) error {
	expireErr := service.checkout.ExpireCheckoutSession(ctx, sessionID)
	if expireErr == nil {
		return nil
	}
	latest, err := service.checkout.FetchCheckoutSession(ctx, sessionID)
	if err == nil && latest.Status != CheckoutSessionOpen {
		return ErrCheckoutInProgress
	}
	return fmt.Errorf("expire replaced checkout session: %w", expireErr)
}

func (service *PaymentService) subscriptionEnded(ctx context.Context, accountID uuid.UUID, stripeSubscriptionID string) (bool, error) {
	subscription, err := service.subscriptions.FindSubscription(ctx, accountID.String(), stripeSubscriptionID)
	if err != nil {
		return false, fmt.Errorf("read subscription of earlier checkout: %w", err)
	}
	return subscription != nil && isTerminalStatus(subscription.Status), nil
}

func (service *PaymentService) replaceCheckout(ctx context.Context, stale, next PendingCheckout) (string, error) {
	replaced, err := service.subscriptions.ReplacePendingCheckout(ctx, next.AccountID.String(), stale.AttemptID, next)
	if err != nil {
		return "", fmt.Errorf("replace checkout: %w", err)
	}
	if !replaced {
		return "", ErrCheckoutInProgress
	}
	return service.openCheckout(ctx, next)
}

func (service *PaymentService) openCheckout(ctx context.Context, pending PendingCheckout) (string, error) {
	session, err := service.checkout.CreateCheckoutSession(ctx, CheckoutRequest{
		AccountID:      pending.AccountID,
		PriceID:        pending.PriceID,
		Mode:           CheckoutModeSubscription,
		CustomerID:     pending.CustomerID,
		IdempotencyKey: checkoutKeyPrefix + pending.AttemptID.String(),
		ReturnBaseURL:  pending.ReturnBaseURL,
		ExpiresAt:      pending.ExpiresAt,
	})
	if errors.Is(err, ErrCheckoutInProgress) {
		return "", err
	}
	if err != nil {
		service.releaseCheckout(ctx, pending)
		return "", err
	}
	saved, err := service.subscriptions.SaveCheckoutSession(ctx, pending.AccountID.String(), pending.AccountID, pending.AttemptID, session.ID)
	if err != nil {
		service.releaseCheckout(ctx, pending)
		return "", fmt.Errorf("save checkout session: %w", err)
	}
	if !saved {
		if err := service.checkout.ExpireCheckoutSession(context.WithoutCancel(ctx), session.ID); err != nil {
			slog.Error("Expire superseded checkout session", "error", err)
		}
		return "", ErrCheckoutInProgress
	}
	return session.URL, nil
}

func (service *PaymentService) releaseCheckout(ctx context.Context, pending PendingCheckout) {
	err := service.subscriptions.ReleasePendingCheckout(context.WithoutCancel(ctx), pending.AccountID.String(), pending.AccountID, pending.AttemptID)
	if err != nil {
		slog.Error("Release pending checkout", "error", err)
	}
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

func (service *PaymentService) HandleWebhookEvent(ctx context.Context, event WebhookEvent) error {
	switch event.Type {
	case "checkout.session.completed":
		return service.handleCheckoutCompleted(ctx, event.Raw)
	case "customer.subscription.created", "customer.subscription.updated", "customer.subscription.deleted":
		return service.handleSubscriptionChanged(ctx, event.Raw, event.CreatedAt)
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

	if session.Metadata[metadataKindKey] == adTopUpKind {
		return service.creditAdTopUp(ctx, accountID, session)
	}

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
			PriceID:              subscriptionPriceID(session.Subscription, session.Metadata),
			Status:               checkoutSubscriptionStatus(session.PaymentStatus),
		})
	default:
		err = service.purchases.UpsertPurchase(ctx, accountID.String(), Purchase{
			ID:                      service.newID(),
			AccountID:               accountID,
			StripeCheckoutSessionID: session.ID,
			PriceID:                 session.Metadata[metadataPriceIDKey],
			Status:                  string(session.PaymentStatus),
		})
	}
	if err != nil {
		return fmt.Errorf("persist checkout completion: %w", err)
	}

	service.sendConfirmationEmail(ctx, session.CustomerDetails)
	return nil
}

func (service *PaymentService) creditAdTopUp(ctx context.Context, accountID uuid.UUID, session stripe.CheckoutSession) error {
	if service.adTopUps == nil {
		return errors.New("ad top-up completed but ad credits are not configured")
	}
	if session.PaymentStatus != stripe.CheckoutSessionPaymentStatusPaid {
		return nil
	}
	if err := service.adTopUps.CreditTopUp(ctx, accountID, session.ID, session.AmountTotal); err != nil {
		return fmt.Errorf("credit ad top-up: %w", err)
	}
	return nil
}

func checkoutSubscriptionStatus(payment stripe.CheckoutSessionPaymentStatus) SubscriptionStatus {
	if payment == stripe.CheckoutSessionPaymentStatusUnpaid {
		return SubscriptionStatusIncomplete
	}
	return SubscriptionStatusActive
}

func (service *PaymentService) handleSubscriptionChanged(ctx context.Context, raw []byte, eventAt time.Time) error {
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
	eventAt = eventAt.UTC()

	err = service.subscriptions.UpsertSubscription(ctx, accountID.String(), Subscription{
		ID:                   service.newID(),
		AccountID:            accountID,
		StripeCustomerID:     subscription.Customer.ID,
		StripeSubscriptionID: subscription.ID,
		PriceID:              subscriptionPriceID(&subscription, subscription.Metadata),
		Status:               SubscriptionStatus(subscription.Status),
		CurrentPeriodEnd:     subscriptionPeriodEnd(&subscription),
		CancelAtPeriodEnd:    subscription.CancelAtPeriodEnd,
		CancelAt:             optionalUnixTime(subscription.CancelAt),
		EventAt:              &eventAt,
	})
	if err != nil {
		return fmt.Errorf("persist subscription change: %w", err)
	}
	return nil
}

func pricedItem(subscription *stripe.Subscription) *stripe.SubscriptionItem {
	if subscription.Items == nil {
		return nil
	}
	for _, item := range subscription.Items.Data {
		if item != nil && item.Price != nil && item.Price.ID != "" {
			return item
		}
	}
	return nil
}

func subscriptionPriceID(subscription *stripe.Subscription, metadata map[string]string) string {
	if item := pricedItem(subscription); item != nil {
		return item.Price.ID
	}
	return metadata[metadataPriceIDKey]
}

func subscriptionPeriodEnd(subscription *stripe.Subscription) *time.Time {
	if subscription.Items == nil {
		return nil
	}
	for _, item := range subscription.Items.Data {
		if item != nil && item.CurrentPeriodEnd > 0 {
			return optionalUnixTime(item.CurrentPeriodEnd)
		}
	}
	return nil
}

func optionalUnixTime(seconds int64) *time.Time {
	if seconds <= 0 {
		return nil
	}
	moment := time.Unix(seconds, 0).UTC()
	return &moment
}

func isTerminalStatus(status SubscriptionStatus) bool {
	return slices.Contains(terminalSubscriptionStatuses, status)
}

func mergeSubscription(stored, incoming Subscription) (Subscription, bool) {
	if !supersedes(incoming, stored) {
		return stored, false
	}
	merged := stored
	merged.Status = incoming.Status
	merged.PriceID = cmp.Or(incoming.PriceID, stored.PriceID)
	merged.CurrentPeriodEnd = incoming.CurrentPeriodEnd
	merged.CancelAtPeriodEnd = incoming.CancelAtPeriodEnd
	merged.CancelAt = incoming.CancelAt
	merged.EventAt = incoming.EventAt
	return merged, true
}

func supersedes(incoming, stored Subscription) bool {
	switch {
	case incoming.EventAt == nil:
		return false
	case isTerminalStatus(incoming.Status) != isTerminalStatus(stored.Status):
		return isTerminalStatus(incoming.Status)
	case stored.EventAt == nil:
		return true
	case !incoming.EventAt.Equal(*stored.EventAt):
		return incoming.EventAt.After(*stored.EventAt)
	default:
		return compareSameInstant(incoming, stored) > 0
	}
}

func compareSameInstant(a, b Subscription) int {
	return cmp.Or(
		cmp.Compare(statusProgress(a.Status), statusProgress(b.Status)),
		cmp.Compare(unixOrZero(a.CurrentPeriodEnd), unixOrZero(b.CurrentPeriodEnd)),
		cmp.Compare(renewalPreference(a), renewalPreference(b)),
		cmp.Compare(unixOrZero(a.CancelAt), unixOrZero(b.CancelAt)),
		cmp.Compare(a.PriceID, b.PriceID),
	)
}

func statusProgress(status SubscriptionStatus) int {
	return slices.Index(subscriptionStatusProgress, status)
}

func renewalPreference(subscription Subscription) int {
	if subscription.CancelAtPeriodEnd || subscription.CancelAt != nil {
		return 0
	}
	return 1
}

func unixOrZero(moment *time.Time) int64 {
	if moment == nil {
		return 0
	}
	return moment.Unix()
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
