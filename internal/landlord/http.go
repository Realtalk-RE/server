package landlord

import (
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"math"
	"net/http"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

const maxRequestBytes = 16 << 10

// HTTPHandler owns the landlord-tool routes.
type HTTPHandler struct{ landlord *Service }

// NewHTTPHandler returns a handler backed by service.
func NewHTTPHandler(service *Service) *HTTPHandler { return &HTTPHandler{landlord: service} }

// PublicRoutes registers the reads. Mount them behind optional
// authentication so a signed-in viewer also sees their own review.
func (handler *HTTPHandler) PublicRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/managers", handler.ListManagers)
	mux.HandleFunc("GET /api/v1/prices", handler.PriceZips)
	mux.HandleFunc("GET /api/v1/prices/{zip}", handler.Prices)
	mux.HandleFunc("GET /api/v1/shared-deals/{token}", handler.SharedDeal)
}

// Routes registers the writes, behind required authentication.
func (handler *HTTPHandler) Routes(mux *http.ServeMux) {
	mux.HandleFunc("POST /api/v1/managers", handler.AddManager)
	mux.HandleFunc("PUT /api/v1/managers/{id}/review", handler.SaveReview)
	mux.HandleFunc("DELETE /api/v1/managers/{id}/review", handler.DeleteReview)
	mux.HandleFunc("POST /api/v1/prices", handler.ReportPrice)
	mux.HandleFunc("DELETE /api/v1/prices/reports/{id}", handler.DeletePriceReport)
	mux.HandleFunc("POST /api/v1/shared-deals", handler.ShareDeal)
	mux.HandleFunc("DELETE /api/v1/shared-deals/{token}", handler.UnshareDeal)
}

// M A N A G E R S --------------------------------- //

type ratingsView struct {
	PaysOnTime     float64 `json:"pays_on_time"`
	NoSurpriseFees float64 `json:"no_surprise_fees"`
	AnswersFast    float64 `json:"answers_fast"`
	GoodTenants    float64 `json:"good_tenants"`
}

type reviewView struct {
	Handle     string      `json:"handle"`
	AvatarURL  string      `json:"avatar_url"`
	Ratings    ratingsView `json:"ratings"`
	Doors      int         `json:"doors"`
	Months     int         `json:"months"`
	LateMonths int         `json:"late_months"`
	Body       string      `json:"body"`
	UpdatedAt  string      `json:"updated_at"`
}

type managerView struct {
	ID         uuid.UUID   `json:"id"`
	Market     string      `json:"market"`
	Name       string      `json:"name"`
	Area       string      `json:"area"`
	Fees       string      `json:"fees"`
	Reviews    int         `json:"reviews"`
	Overall    float64     `json:"overall"` // 0 with no reviews
	Ratings    ratingsView `json:"ratings"`
	Months     int         `json:"months"`
	LateMonths int         `json:"late_months"`
	Featured   *reviewView `json:"featured"`
	Mine       *reviewView `json:"mine"`
}

func round1(value float64) float64 { return math.Round(value*10) / 10 }

func toRatingsView(ratings Ratings) ratingsView {
	return ratingsView{round1(ratings.PaysOnTime), round1(ratings.NoSurpriseFees), round1(ratings.AnswersFast), round1(ratings.GoodTenants)}
}

func toReviewView(review *Review) *reviewView {
	if review == nil {
		return nil
	}
	return &reviewView{
		Handle: review.Handle, AvatarURL: review.AvatarURL, Ratings: toRatingsView(review.Ratings),
		Doors: review.Doors, Months: review.Months, LateMonths: review.LateMonths, Body: review.Body,
		UpdatedAt: review.UpdatedAt.UTC().Format(time.RFC3339),
	}
}

func toManagerView(m Manager) managerView {
	view := managerView{
		ID: m.ID, Market: m.Market, Name: m.Name, Area: m.Area, Fees: m.Fees, Reviews: m.Reviews,
		Ratings: toRatingsView(m.Ratings), Months: m.Months, LateMonths: m.LateMonths,
		Featured: toReviewView(m.Featured), Mine: toReviewView(m.Mine),
	}
	if m.Reviews > 0 {
		view.Overall = round1(m.Ratings.Overall())
	}
	return view
}

// ListManagers handles GET /api/v1/managers?market=PHX.
func (handler *HTTPHandler) ListManagers(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	managers, err := handler.landlord.Managers(r.Context(), viewer, r.URL.Query().Get("market"))
	if err != nil {
		writeLandlordError(w, "list managers", err)
		return
	}
	views := make([]managerView, 0, len(managers))
	for _, m := range managers {
		views = append(views, toManagerView(m))
	}
	writeJSON(w, http.StatusOK, map[string]any{"managers": views})
}

// AddManager handles POST /api/v1/managers.
func (handler *HTTPHandler) AddManager(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	var request struct {
		Market string `json:"market"`
		Name   string `json:"name"`
		Area   string `json:"area"`
		Fees   string `json:"fees"`
	}
	if !decodeJSON(w, r, &request) {
		return
	}
	manager, err := handler.landlord.AddManager(r.Context(), actor, NewManager(request))
	if err != nil {
		writeLandlordError(w, "add manager", err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"manager": toManagerView(manager)})
}

// SaveReview handles PUT /api/v1/managers/{id}/review.
func (handler *HTTPHandler) SaveReview(w http.ResponseWriter, r *http.Request) {
	actor, id, ok := actorAndID(w, r)
	if !ok {
		return
	}
	var request struct {
		PaysOnTime     int    `json:"pays_on_time"`
		NoSurpriseFees int    `json:"no_surprise_fees"`
		AnswersFast    int    `json:"answers_fast"`
		GoodTenants    int    `json:"good_tenants"`
		Doors          int    `json:"doors"`
		Months         int    `json:"months"`
		LateMonths     int    `json:"late_months"`
		Body           string `json:"body"`
	}
	if !decodeJSON(w, r, &request) {
		return
	}
	manager, err := handler.landlord.Review(r.Context(), actor, id, NewReview(request))
	if err != nil {
		writeLandlordError(w, "save review", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"manager": toManagerView(manager)})
}

// DeleteReview handles DELETE /api/v1/managers/{id}/review.
func (handler *HTTPHandler) DeleteReview(w http.ResponseWriter, r *http.Request) {
	actor, id, ok := actorAndID(w, r)
	if !ok {
		return
	}
	manager, err := handler.landlord.DeleteReview(r.Context(), actor, id)
	if err != nil {
		writeLandlordError(w, "delete review", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"manager": toManagerView(manager)})
}

// P R I C E S ------------------------------------- //

type serviceView struct {
	ID    string `json:"id"`
	Label string `json:"label"`
}

func servicesView() []serviceView {
	views := make([]serviceView, 0, len(Services))
	for _, s := range Services {
		views = append(views, serviceView{s.ID, s.Label})
	}
	return views
}

// PriceZips handles GET /api/v1/prices: the zips with something to show and
// the services members can report.
func (handler *HTTPHandler) PriceZips(w http.ResponseWriter, r *http.Request) {
	zips, err := handler.landlord.PriceZips(r.Context())
	if err != nil {
		writeLandlordError(w, "price zips", err)
		return
	}
	type zipView struct {
		Zip      string `json:"zip"`
		Services int    `json:"services"`
	}
	views := make([]zipView, 0, len(zips))
	for _, z := range zips {
		views = append(views, zipView{z.Zip, z.Services})
	}
	w.Header().Set("Cache-Control", "public, max-age=300")
	writeJSON(w, http.StatusOK, map[string]any{"zips": views, "services": servicesView(), "min_reports": MinReports})
}

// Prices handles GET /api/v1/prices/{zip}.
func (handler *HTTPHandler) Prices(w http.ResponseWriter, r *http.Request) {
	zip := r.PathValue("zip")
	lines, err := handler.landlord.Prices(r.Context(), zip)
	if err != nil {
		writeLandlordError(w, "prices", err)
		return
	}
	type lineView struct {
		Service string `json:"service"`
		Label   string `json:"label"`
		Median  int    `json:"median"`
		Low     int    `json:"low"`
		High    int    `json:"high"`
		Reports int    `json:"reports"`
	}
	views := make([]lineView, 0, len(lines))
	var latest time.Time
	for _, line := range lines {
		views = append(views, lineView{line.Service, ServiceLabel(line.Service), line.Median, line.Low, line.High, line.Reports})
		if line.Latest.After(latest) {
			latest = line.Latest
		}
	}
	asOf := ""
	if !latest.IsZero() {
		asOf = latest.Format("2006-01-02")
	}
	w.Header().Set("Cache-Control", "public, max-age=300")
	writeJSON(w, http.StatusOK, map[string]any{"zip": zip, "prices": views, "as_of": asOf, "min_reports": MinReports})
}

func (handler *HTTPHandler) ReportPrice(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	var request struct {
		Zip     string `json:"zip"`
		Service string `json:"service"`
		Amount  int    `json:"amount"`
		PaidOn  string `json:"paid_on"`
	}
	if !decodeJSON(w, r, &request) {
		return
	}
	id, err := handler.landlord.ReportPrice(r.Context(), actor, request.Zip, request.Service, request.Amount, request.PaidOn)
	if err != nil {
		writeLandlordError(w, "report price", err)
		return
	}
	w.Header().Set("Location", "/api/v1/prices/reports/"+id.String())
	w.WriteHeader(http.StatusNoContent)
}

func (handler *HTTPHandler) DeletePriceReport(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	if err := handler.landlord.DeletePriceReport(r.Context(), actor, r.PathValue("id")); err != nil {
		writeLandlordError(w, "delete price report", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// S H A R E D   D E A L S ------------------------- //

type sharedDealView struct {
	SenderName string `json:"sender_name"`
	Phone      string `json:"phone"`
	Image      string `json:"image"`
	ImageAlt   string `json:"image_alt"`
	Statement  string `json:"statement"`
	Breakdown  []Line `json:"breakdown"`
	Caption    string `json:"caption"`
	ExpiresAt  string `json:"expires_at"`
}

func toSharedDealView(deal SharedDeal) sharedDealView {
	return sharedDealView{
		SenderName: deal.SenderName, Phone: deal.Phone, Image: deal.Image, ImageAlt: deal.ImageAlt,
		Statement: deal.Statement, Breakdown: deal.Breakdown, Caption: deal.Caption,
		ExpiresAt: deal.ExpiresAt.UTC().Format(time.RFC3339),
	}
}

// ShareDeal handles POST /api/v1/shared-deals; the answer carries the link
// path, which is the only way to reach the deal.
func (handler *HTTPHandler) ShareDeal(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	var request struct {
		SenderName string `json:"sender_name"`
		Phone      string `json:"phone"`
		Image      string `json:"image"`
		ImageAlt   string `json:"image_alt"`
		Statement  string `json:"statement"`
		Breakdown  []Line `json:"breakdown"`
		Caption    string `json:"caption"`
	}
	if !decodeJSON(w, r, &request) {
		return
	}
	deal, err := handler.landlord.ShareDeal(r.Context(), actor, NewSharedDeal(request))
	if err != nil {
		writeLandlordError(w, "share deal", err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{
		"token": deal.Token,
		"path":  "/share/" + deal.Token,
		"deal":  toSharedDealView(deal),
	})
}

// SharedDeal handles GET /api/v1/shared-deals/{token}. Anyone with the link.
func (handler *HTTPHandler) SharedDeal(w http.ResponseWriter, r *http.Request) {
	deal, err := handler.landlord.SharedDeal(r.Context(), r.PathValue("token"))
	if err != nil {
		writeLandlordError(w, "shared deal", err)
		return
	}
	// Private to whoever holds the link: never cached by a shared cache.
	w.Header().Set("Cache-Control", "private, no-store")
	w.Header().Set("X-Robots-Tag", "noindex")
	writeJSON(w, http.StatusOK, map[string]any{"deal": toSharedDealView(deal)})
}

// UnshareDeal handles DELETE /api/v1/shared-deals/{token}.
func (handler *HTTPHandler) UnshareDeal(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	if err := handler.landlord.UnshareDeal(r.Context(), actor, r.PathValue("token")); err != nil {
		writeLandlordError(w, "unshare deal", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// H E L P E R S ----------------------------------- //

func writeLandlordError(w http.ResponseWriter, action string, err error) {
	switch {
	case errors.Is(err, ErrInvalid):
		writeError(w, http.StatusBadRequest, err.Error())
	case errors.Is(err, ErrNotFound):
		writeError(w, http.StatusNotFound, "not found")
	case errors.Is(err, ErrDuplicate), errors.Is(err, ErrProfileMissing):
		writeError(w, http.StatusConflict, err.Error())
	default:
		slog.Error("Landlord request failed", "action", action, "error", err)
		writeError(w, http.StatusInternalServerError, "something went wrong")
	}
}

func requireActor(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	actor, ok := accounts.UserID(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
	}
	return actor, ok
}

func actorAndID(w http.ResponseWriter, r *http.Request) (uuid.UUID, uuid.UUID, bool) {
	actor, ok := requireActor(w, r)
	if !ok {
		return uuid.Nil, uuid.Nil, false
	}
	id, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		writeError(w, http.StatusNotFound, "not found")
		return uuid.Nil, uuid.Nil, false
	}
	return actor, id, true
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

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}

func writeError(w http.ResponseWriter, status int, message string) {
	writeJSON(w, status, map[string]string{"error": message})
}
