package payments

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"strings"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
	stripewebhook "github.com/stripe/stripe-go/v84/webhook"
)

// maxWebhookBodyBytes bounds how large a Stripe webhook request body is
// allowed to be. Stripe's own payloads are well under this.
const maxWebhookBodyBytes = 1 << 20

const (
	alreadySubscribedMessage  = "You already have Plus. Manage it in Settings."
	checkoutInProgressMessage = "A checkout is already starting. Try again in a moment."
	needsAttentionMessage     = "Your Plus subscription needs attention. Update billing in Settings."
)

// CheckoutSessionCreatorService is the application capability the
// create-checkout-session HTTP route needs.
type CheckoutSessionCreatorService interface {
	CreateCheckoutSession(ctx context.Context, accountID uuid.UUID, priceID string, mode CheckoutMode, idempotencyKey string, returnBaseURL string) (string, error)
}

// WebhookEventHandler is the application capability the webhook HTTP route
// needs.
type WebhookEventHandler interface {
	HandleWebhookEvent(ctx context.Context, event WebhookEvent) error
}

// MembershipPricingService is the application capability the
// membership-prices HTTP route needs.
type MembershipPricingService interface {
	MembershipPrices(ctx context.Context) (MembershipPrices, error)
}

// HTTPHandler owns the HTTP-facing payment routes.
type HTTPHandler struct {
	checkout      CheckoutSessionCreatorService
	webhooks      WebhookEventHandler
	membership    MembershipPricingService
	webhookSecret string

	// allowedOrigins are the web origins a checkout may send the browser
	// back to. Only a request Origin on this list is trusted as the
	// success/cancel destination, so the route can't be used as an open
	// redirect.
	allowedOrigins map[string]struct{}

	// defaultOrigin is where checkout returns when the request carries no
	// trusted Origin/Referer. It is always one of allowedOrigins (the public
	// web origin when there is one), never the API's own BASE_URL, which has
	// no /billing pages.
	defaultOrigin string

	// Set by EnableBilling (billing.go); the billing routes 404 without them.
	subscriptionReader SubscriptionReader
	portal             PortalSessionCreator
	prices             PriceFetcher
}

// NewHTTPHandler returns a handler backed by service. webhookSecret verifies
// the Stripe-Signature header on incoming webhook requests. allowedOrigins
// (the same list CORS uses) are the web origins Stripe Checkout may return
// the browser to.
func NewHTTPHandler(service *PaymentService, webhookSecret string, allowedOrigins []string) *HTTPHandler {
	origins := make(map[string]struct{}, len(allowedOrigins))
	for _, origin := range allowedOrigins {
		origins[strings.TrimRight(origin, "/")] = struct{}{}
	}
	return &HTTPHandler{checkout: service, webhooks: service, membership: service, webhookSecret: webhookSecret, allowedOrigins: origins, defaultOrigin: defaultWebOrigin(allowedOrigins)}
}

// defaultWebOrigin picks the fallback return origin from the allowed list:
// the first public https origin, else the first origin listed.
func defaultWebOrigin(allowedOrigins []string) string {
	first := ""
	for _, origin := range allowedOrigins {
		origin = strings.TrimRight(origin, "/")
		if origin == "" {
			continue
		}
		if first == "" {
			first = origin
		}
		parsed, err := url.Parse(origin)
		if err != nil {
			continue
		}
		host := parsed.Hostname()
		if parsed.Scheme == "https" && host != "localhost" && host != "127.0.0.1" {
			return origin
		}
	}
	return first
}

// returnOrigin picks the web origin Stripe Checkout's success and cancel
// links should return to: the request's Origin header (or, failing that, the
// origin of its Referer), but only when it is one of the allowed origins.
// Anything else returns the default allowed web origin (see defaultWebOrigin).
func (handler *HTTPHandler) returnOrigin(r *http.Request) string {
	candidates := []string{r.Header.Get("Origin")}
	if referer, err := url.Parse(r.Header.Get("Referer")); err == nil && referer.Scheme != "" && referer.Host != "" {
		candidates = append(candidates, referer.Scheme+"://"+referer.Host)
	}
	for _, candidate := range candidates {
		candidate = strings.TrimRight(candidate, "/")
		if _, ok := handler.allowedOrigins[candidate]; ok && candidate != "" {
			return candidate
		}
	}
	return handler.defaultOrigin
}

func (handler *HTTPHandler) ReturnOrigin(r *http.Request) string {
	return handler.returnOrigin(r)
}

// CreateCheckoutSessionRequest is the JSON body accepted by POST
// /api/v1/checkout-sessions.
type CreateCheckoutSessionRequest struct {
	PriceID string       `json:"price_id"`
	Mode    CheckoutMode `json:"mode"`
}

func (handler *HTTPHandler) CreateCheckoutSession(w http.ResponseWriter, r *http.Request) {
	accountID, ok := accounts.UserID(r.Context())
	if !ok {
		writePaymentError(w, http.StatusUnauthorized, "authentication required")
		return
	}

	var request CreateCheckoutSessionRequest
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&request); err != nil {
		writePaymentError(w, http.StatusBadRequest, "invalid JSON request")
		return
	}
	if err := decoder.Decode(&struct{}{}); err != io.EOF {
		writePaymentError(w, http.StatusBadRequest, "request body must contain one JSON object")
		return
	}

	checkoutURL, err := handler.checkout.CreateCheckoutSession(r.Context(), accountID, request.PriceID, request.Mode, r.Header.Get("Idempotency-Key"), handler.returnOrigin(r))
	if errors.Is(err, ErrInvalidCheckout) {
		writePaymentError(w, http.StatusBadRequest, err.Error())
		return
	}
	if errors.Is(err, ErrSubscriptionNeedsAttention) {
		writePaymentError(w, http.StatusConflict, needsAttentionMessage)
		return
	}
	if errors.Is(err, ErrAlreadySubscribed) {
		writePaymentError(w, http.StatusConflict, alreadySubscribedMessage)
		return
	}
	if errors.Is(err, ErrCheckoutInProgress) {
		writePaymentError(w, http.StatusConflict, checkoutInProgressMessage)
		return
	}
	if err != nil {
		slog.Error("Create checkout session", "error", err)
		writePaymentError(w, http.StatusInternalServerError, "could not create checkout session")
		return
	}

	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]string{"url": checkoutURL})
}

// membershipPriceView is the JSON shape of a single Price in the
// GET /api/v1/membership/prices response.
type membershipPriceView struct {
	PriceID    string `json:"price_id"`
	UnitAmount int64  `json:"unit_amount"`
	Currency   string `json:"currency"`
	Interval   string `json:"interval"`
}

// MembershipPrices handles GET /api/v1/membership/prices. It is mounted
// outside the Clerk-authenticated API mux: pricing is shown to signed-out
// visitors deciding whether to sign up, not just existing accounts.
func (handler *HTTPHandler) MembershipPrices(w http.ResponseWriter, r *http.Request) {
	prices, err := handler.membership.MembershipPrices(r.Context())
	if err != nil {
		slog.Error("Fetch membership prices", "error", err)
		writePaymentError(w, http.StatusInternalServerError, "could not load membership prices")
		return
	}

	response := struct {
		Monthly *membershipPriceView `json:"monthly"`
		Yearly  *membershipPriceView `json:"yearly"`
	}{
		Monthly: toMembershipPriceView(prices.Monthly),
		Yearly:  toMembershipPriceView(prices.Yearly),
	}

	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(response)
}

func toMembershipPriceView(price *Price) *membershipPriceView {
	if price == nil {
		return nil
	}
	return &membershipPriceView{
		PriceID:    price.ID,
		UnitAmount: price.UnitAmount,
		Currency:   price.Currency,
		Interval:   price.Interval,
	}
}

func (handler *HTTPHandler) Webhook(w http.ResponseWriter, r *http.Request) {
	payload, err := io.ReadAll(http.MaxBytesReader(w, r.Body, maxWebhookBodyBytes))
	if err != nil {
		writePaymentError(w, http.StatusBadRequest, "could not read request body")
		return
	}

	event, err := stripewebhook.ConstructEvent(payload, r.Header.Get("Stripe-Signature"), handler.webhookSecret)
	if err != nil {
		slog.Debug("Rejected Stripe webhook", "error", err)
		writePaymentError(w, http.StatusBadRequest, "invalid webhook signature")
		return
	}

	if err := handler.webhooks.HandleWebhookEvent(r.Context(), WebhookEvent{Type: string(event.Type), Raw: event.Data.Raw, CreatedAt: time.Unix(event.Created, 0).UTC()}); err != nil {
		slog.Error("Handle Stripe webhook event", "type", event.Type, "error", err)
		writePaymentError(w, http.StatusInternalServerError, "could not process webhook event")
		return
	}

	w.WriteHeader(http.StatusOK)
}

func writePaymentError(w http.ResponseWriter, status int, message string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": message})
}
