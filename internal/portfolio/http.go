package portfolio

import (
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

const maxRequestBytes = 8 << 10

type HTTPHandler struct{ portfolio *Service }

func NewHTTPHandler(service *Service) *HTTPHandler { return &HTTPHandler{portfolio: service} }

func (handler *HTTPHandler) Routes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/portfolio", handler.List)
	mux.HandleFunc("POST /api/v1/portfolio", handler.Add)
	mux.HandleFunc("PUT /api/v1/portfolio/{id}", handler.Edit)
	mux.HandleFunc("DELETE /api/v1/portfolio/{id}", handler.Remove)
}

type inputView struct {
	Name            string `json:"name"`
	Address         string `json:"address"`
	City            string `json:"city"`
	Market          string `json:"market"`
	Type            string `json:"type"`
	Units           int    `json:"units"`
	PurchasePrice   int    `json:"purchase_price"`
	CurrentValue    int    `json:"current_value"`
	LoanBalance     int    `json:"loan_balance"`
	MonthlyRent     int    `json:"monthly_rent"`
	MonthlyMortgage int    `json:"monthly_mortgage"`
	MonthlyExpenses int    `json:"monthly_expenses"`
}

type propertyView struct {
	ID string `json:"id"`
	inputView
	MonthlyCashFlow int    `json:"monthly_cash_flow"`
	Value           int    `json:"value"`
	Equity          int    `json:"equity"`
	UpdatedAt       string `json:"updated_at"`
}

type summaryView struct {
	Properties      int `json:"properties"`
	Doors           int `json:"doors"`
	Markets         int `json:"markets"`
	MonthlyRent     int `json:"monthly_rent"`
	MonthlyCashFlow int `json:"monthly_cash_flow"`
	Value           int `json:"value"`
	Equity          int `json:"equity"`
}

func (view inputView) toInput() Input {
	return Input(view)
}

func toPropertyView(property Property) propertyView {
	return propertyView{
		ID:              property.ID.String(),
		inputView:       inputView(property.Input),
		MonthlyCashFlow: property.MonthlyCashFlow(),
		Value:           property.Value(),
		Equity:          property.Equity(),
		UpdatedAt:       property.UpdatedAt.UTC().Format(time.RFC3339),
	}
}

func (handler *HTTPHandler) List(w http.ResponseWriter, r *http.Request) {
	owner, ok := requireOwner(w, r)
	if !ok {
		return
	}
	properties, summary, err := handler.portfolio.List(r.Context(), owner)
	if err != nil {
		writePortfolioError(w, "list", err)
		return
	}
	views := make([]propertyView, 0, len(properties))
	for _, property := range properties {
		views = append(views, toPropertyView(property))
	}
	w.Header().Set("Cache-Control", "no-store")
	writeJSON(w, http.StatusOK, map[string]any{"properties": views, "summary": summaryView(summary)})
}

func (handler *HTTPHandler) Add(w http.ResponseWriter, r *http.Request) {
	owner, ok := requireOwner(w, r)
	if !ok {
		return
	}
	var body inputView
	if !decodeJSON(w, r, &body) {
		return
	}
	property, err := handler.portfolio.Add(r.Context(), owner, body.toInput())
	if err != nil {
		writePortfolioError(w, "add", err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"property": toPropertyView(property)})
}

func (handler *HTTPHandler) Edit(w http.ResponseWriter, r *http.Request) {
	owner, id, ok := ownerAndID(w, r)
	if !ok {
		return
	}
	var body inputView
	if !decodeJSON(w, r, &body) {
		return
	}
	property, err := handler.portfolio.Edit(r.Context(), owner, id, body.toInput())
	if err != nil {
		writePortfolioError(w, "edit", err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"property": toPropertyView(property)})
}

func (handler *HTTPHandler) Remove(w http.ResponseWriter, r *http.Request) {
	owner, id, ok := ownerAndID(w, r)
	if !ok {
		return
	}
	if err := handler.portfolio.Remove(r.Context(), owner, id); err != nil {
		writePortfolioError(w, "remove", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func writePortfolioError(w http.ResponseWriter, action string, err error) {
	switch {
	case errors.Is(err, ErrInvalid):
		writeError(w, http.StatusBadRequest, err.Error())
	case errors.Is(err, ErrNotFound):
		writeError(w, http.StatusNotFound, "not found")
	default:
		slog.Error("Portfolio request failed", "action", action, "error", err)
		writeError(w, http.StatusInternalServerError, "something went wrong")
	}
}

func requireOwner(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	owner, ok := accounts.UserID(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
	}
	return owner, ok
}

func ownerAndID(w http.ResponseWriter, r *http.Request) (uuid.UUID, uuid.UUID, bool) {
	owner, ok := requireOwner(w, r)
	if !ok {
		return uuid.Nil, uuid.Nil, false
	}
	id, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		writeError(w, http.StatusNotFound, "not found")
		return uuid.Nil, uuid.Nil, false
	}
	return owner, id, true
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
