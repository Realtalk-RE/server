package ads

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
)

const maxRequestBytes = 8 << 10

const notReviewerMessage = "reviewer access required"

type UseCases interface {
	CreateAd(ctx context.Context, accountID uuid.UUID, input NewAd) (Ad, error)
	Dashboard(ctx context.Context, accountID uuid.UUID) (Dashboard, error)
	ChangeStatus(ctx context.Context, accountID, adID uuid.UUID, to AdStatus) error
	StartTopUp(ctx context.Context, accountID uuid.UUID, amountCents int64, returnBaseURL string) (string, error)
	Pending(ctx context.Context, actor uuid.UUID) ([]Ad, error)
	Review(ctx context.Context, actor, adID uuid.UUID, decision Decision) error
	Serve(ctx context.Context, topic Topic) (*Ad, error)
	Click(ctx context.Context, adID uuid.UUID) (string, error)
}

type HTTPHandler struct {
	ads          UseCases
	reviewers    ReviewerCheck
	returnOrigin func(*http.Request) string
}

func NewHTTPHandler(ads UseCases, reviewers ReviewerCheck, returnOrigin func(*http.Request) string) *HTTPHandler {
	return &HTTPHandler{ads: ads, reviewers: reviewers, returnOrigin: returnOrigin}
}

func (handler *HTTPHandler) PublicRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/ads", handler.Serve)
	mux.HandleFunc("GET /api/v1/ads/{id}/click", handler.Click)
}

func (handler *HTTPHandler) Routes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/me/ads", handler.Mine)
	mux.HandleFunc("POST /api/v1/me/ads", handler.Create)
	mux.HandleFunc("PUT /api/v1/me/ads/{id}/status", handler.ChangeStatus)
	mux.HandleFunc("POST /api/v1/me/ads/top-ups", handler.TopUp)
	mux.HandleFunc("GET /api/v1/review/ads", handler.ReviewQueue)
	mux.HandleFunc("PATCH /api/v1/review/ads/{id}", handler.Review)
}

type servedAdView struct {
	ID        uuid.UUID `json:"id"`
	Headline  string    `json:"headline"`
	Body      string    `json:"body"`
	CTA       string    `json:"cta"`
	Host      string    `json:"host"`
	ClickPath string    `json:"click_path"`
}

type adView struct {
	ID         uuid.UUID `json:"id"`
	Headline   string    `json:"headline"`
	Body       string    `json:"body"`
	CTA        string    `json:"cta"`
	URL        string    `json:"url"`
	Topic      Topic     `json:"topic"`
	Status     AdStatus  `json:"status"`
	CreatedAt  string    `json:"created_at"`
	Views      int64     `json:"views"`
	Clicks     int64     `json:"clicks"`
	SpentCents int64     `json:"spent_cents"`
}

func toAdView(ad Ad) adView {
	return adView{
		ID:         ad.ID,
		Headline:   ad.Headline,
		Body:       ad.Body,
		CTA:        ad.CTA,
		URL:        ad.URL,
		Topic:      ad.Topic,
		Status:     ad.Status,
		CreatedAt:  ad.CreatedAt.UTC().Format(time.RFC3339),
		Views:      ad.Views,
		Clicks:     ad.Clicks,
		SpentCents: ad.SpentCents(),
	}
}

func toAdViews(ads []Ad) []adView {
	views := make([]adView, 0, len(ads))
	for _, ad := range ads {
		views = append(views, toAdView(ad))
	}
	return views
}

type createAdRequest struct {
	Headline string `json:"headline"`
	Body     string `json:"body"`
	CTA      string `json:"cta"`
	URL      string `json:"url"`
	Topic    Topic  `json:"topic"`
}

type statusRequest struct {
	Status AdStatus `json:"status"`
}

type topUpRequest struct {
	AmountCents int64 `json:"amount_cents"`
}

type reviewRequest struct {
	Decision Decision `json:"decision"`
}

func (handler *HTTPHandler) Serve(w http.ResponseWriter, r *http.Request) {
	topic, err := ParseTopic(r.URL.Query().Get("topic"))
	if err != nil {
		writeAdError(w, "serve ad", err)
		return
	}
	ad, err := handler.ads.Serve(r.Context(), topic)
	if err != nil {
		writeAdError(w, "serve ad", err)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	if ad == nil {
		writeJSON(w, http.StatusOK, map[string]any{"ad": nil})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ad": servedAdView{
		ID:        ad.ID,
		Headline:  ad.Headline,
		Body:      ad.Body,
		CTA:       ad.CTA,
		Host:      hostOf(ad.URL),
		ClickPath: "/api/v1/ads/" + ad.ID.String() + "/click",
	}})
}

func (handler *HTTPHandler) Click(w http.ResponseWriter, r *http.Request) {
	adID, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		writeError(w, http.StatusNotFound, "ad not found")
		return
	}
	target, err := handler.ads.Click(r.Context(), adID)
	if err != nil {
		writeAdError(w, "click ad", err)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Referrer-Policy", "no-referrer")
	http.Redirect(w, r, target, http.StatusFound)
}

func (handler *HTTPHandler) Mine(w http.ResponseWriter, r *http.Request) {
	accountID, ok := requireUser(w, r)
	if !ok {
		return
	}
	dashboard, err := handler.ads.Dashboard(r.Context(), accountID)
	if err != nil {
		writeAdError(w, "load ad dashboard", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"ads":                  toAdViews(dashboard.Ads),
		"balance_cents":        dashboard.BalanceCents,
		"top_up_amounts":       TopUpAmountsCents,
		"price_cents_per_view": PriceCentsPerView,
	})
}

func (handler *HTTPHandler) Create(w http.ResponseWriter, r *http.Request) {
	accountID, ok := requireUser(w, r)
	if !ok {
		return
	}
	var request createAdRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	ad, err := handler.ads.CreateAd(r.Context(), accountID, NewAd(request))
	if err != nil {
		writeAdError(w, "create ad", err)
		return
	}
	writeJSON(w, http.StatusCreated, toAdView(ad))
}

func (handler *HTTPHandler) ChangeStatus(w http.ResponseWriter, r *http.Request) {
	accountID, ok := requireUser(w, r)
	if !ok {
		return
	}
	adID, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		writeError(w, http.StatusNotFound, "ad not found")
		return
	}
	var request statusRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	if err := handler.ads.ChangeStatus(r.Context(), accountID, adID, request.Status); err != nil {
		writeAdError(w, "change ad status", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (handler *HTTPHandler) TopUp(w http.ResponseWriter, r *http.Request) {
	accountID, ok := requireUser(w, r)
	if !ok {
		return
	}
	var request topUpRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	checkoutURL, err := handler.ads.StartTopUp(r.Context(), accountID, request.AmountCents, handler.returnOrigin(r))
	if err != nil {
		writeAdError(w, "start ad top-up", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"url": checkoutURL})
}

func (handler *HTTPHandler) ReviewQueue(w http.ResponseWriter, r *http.Request) {
	actor, ok := handler.requireReviewer(w, r)
	if !ok {
		return
	}
	pending, err := handler.ads.Pending(r.Context(), actor)
	if err != nil {
		writeAdError(w, "list pending ads", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ads": toAdViews(pending)})
}

func (handler *HTTPHandler) Review(w http.ResponseWriter, r *http.Request) {
	actor, ok := handler.requireReviewer(w, r)
	if !ok {
		return
	}
	adID, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		writeError(w, http.StatusNotFound, "ad not found")
		return
	}
	var request reviewRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	if err := handler.ads.Review(r.Context(), actor, adID, request.Decision); err != nil {
		writeAdError(w, "review ad", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (handler *HTTPHandler) requireReviewer(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	actor, ok := requireUser(w, r)
	if !ok {
		return uuid.Nil, false
	}
	if handler.reviewers == nil || !handler.reviewers.Allowed(r.Context()) {
		writeError(w, http.StatusForbidden, notReviewerMessage)
		return uuid.Nil, false
	}
	return actor, true
}

func hostOf(link string) string {
	parsed, err := url.Parse(link)
	if err != nil {
		return ""
	}
	return strings.TrimPrefix(parsed.Hostname(), "www.")
}

func requireUser(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	accountID, ok := accounts.UserID(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
		return uuid.Nil, false
	}
	return accountID, true
}

func decodeJSON(w http.ResponseWriter, r *http.Request, target any) bool {
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxRequestBytes))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(target); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON request")
		return false
	}
	if err := decoder.Decode(&struct{}{}); err != io.EOF {
		writeError(w, http.StatusBadRequest, "request body must contain one JSON object")
		return false
	}
	return true
}

func writeAdError(w http.ResponseWriter, action string, err error) {
	switch {
	case errors.Is(err, ErrInvalidAd), errors.Is(err, ErrInvalidTopUp), errors.Is(err, ErrInvalidTopic), errors.Is(err, ErrInvalidStatus):
		writeError(w, http.StatusBadRequest, err.Error())
	case errors.Is(err, ErrNotFound):
		writeError(w, http.StatusNotFound, "ad not found")
	case errors.Is(err, ErrTooManyAds):
		writeError(w, http.StatusConflict, "you have reached the limit of ads for one account")
	default:
		slog.Error(action, "error", err)
		writeError(w, http.StatusInternalServerError, "something went wrong")
	}
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}

func writeError(w http.ResponseWriter, status int, message string) {
	writeJSON(w, status, map[string]string{"error": message})
}
