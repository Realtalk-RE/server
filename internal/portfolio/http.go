package portfolio

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"mime"
	"net/http"
	"reflect"
	"strings"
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
	PurchasedOn     string `json:"purchased_on"`
}

type propertyView struct {
	ID string `json:"id"`
	inputView
	MonthlyCashFlow int           `json:"monthly_cash_flow"`
	Value           int           `json:"value"`
	Equity          int           `json:"equity"`
	UpdatedAt       string        `json:"updated_at"`
	ValueAsOf       string        `json:"value_as_of"`
	ValueSource     string        `json:"value_source"`
	History         []historyView `json:"history"`
}

type historyView struct {
	Date  string `json:"date"`
	Value int    `json:"value"`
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

const dateLayout = "2006-01-02"

func formatDate(t time.Time) string {
	if t.IsZero() {
		return ""
	}
	return t.UTC().Format(dateLayout)
}

func (view inputView) toInput() (Input, error) {
	var purchasedOn time.Time
	if view.PurchasedOn != "" {
		parsed, err := time.Parse(dateLayout, view.PurchasedOn)
		if err != nil {
			return Input{}, invalid("purchased_on must be a date like 2024-03-12")
		}
		purchasedOn = parsed
	}
	return Input{
		Name: view.Name, Address: view.Address, City: view.City, Market: view.Market, Type: view.Type,
		Units: view.Units, PurchasePrice: view.PurchasePrice, CurrentValue: view.CurrentValue,
		LoanBalance: view.LoanBalance, MonthlyRent: view.MonthlyRent, MonthlyMortgage: view.MonthlyMortgage,
		MonthlyExpenses: view.MonthlyExpenses, PurchasedOn: purchasedOn,
	}, nil
}

func toInputView(input Input) inputView {
	return inputView{
		Name: input.Name, Address: input.Address, City: input.City, Market: input.Market, Type: input.Type,
		Units: input.Units, PurchasePrice: input.PurchasePrice, CurrentValue: input.CurrentValue,
		LoanBalance: input.LoanBalance, MonthlyRent: input.MonthlyRent, MonthlyMortgage: input.MonthlyMortgage,
		MonthlyExpenses: input.MonthlyExpenses, PurchasedOn: formatDate(input.PurchasedOn),
	}
}

func toPropertyView(property Property) propertyView {
	history := make([]historyView, 0, len(property.History))
	for _, point := range property.History {
		history = append(history, historyView{Date: formatDate(point.Date), Value: point.Value})
	}
	return propertyView{
		ID:              property.ID.String(),
		inputView:       toInputView(property.Input),
		ValueAsOf:       formatDate(property.ValueAsOf),
		ValueSource:     property.ValueSource,
		History:         history,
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
	input, err := body.toInput()
	if err != nil {
		writePortfolioError(w, "add", err)
		return
	}
	property, err := handler.portfolio.Add(r.Context(), owner, input)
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
	input, err := body.toInput()
	if err != nil {
		writePortfolioError(w, "edit", err)
		return
	}
	property, err := handler.portfolio.Edit(r.Context(), owner, id, input)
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
	if !isJSONContentType(r.Header.Get("Content-Type")) {
		writeError(w, http.StatusUnsupportedMediaType, "content type must be application/json")
		return false
	}
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxRequestBytes))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(target); err != nil {
		status, message := describeDecodeError(err)
		writeError(w, status, message)
		return false
	}
	if err := decoder.Decode(&struct{}{}); err != io.EOF {
		if isTooLarge(err) {
			writeError(w, http.StatusRequestEntityTooLarge, messageTooLarge)
			return false
		}
		writeError(w, http.StatusBadRequest, "request body must contain one JSON object")
		return false
	}
	return true
}

const messageTooLarge = "request body is too large"

func isJSONContentType(header string) bool {
	mediaType, _, err := mime.ParseMediaType(header)
	return err == nil && mediaType == "application/json"
}

func isTooLarge(err error) bool {
	var tooLarge *http.MaxBytesError
	return errors.As(err, &tooLarge)
}

func describeDecodeError(err error) (int, string) {
	var syntax *json.SyntaxError
	var wrongType *json.UnmarshalTypeError
	switch {
	case isTooLarge(err):
		return http.StatusRequestEntityTooLarge, messageTooLarge
	case errors.Is(err, io.EOF):
		return http.StatusBadRequest, "request body is empty"
	case errors.As(err, &syntax), errors.Is(err, io.ErrUnexpectedEOF):
		return http.StatusBadRequest, "request body is not valid JSON"
	case errors.As(err, &wrongType):
		if wrongType.Field == "" {
			return http.StatusBadRequest, "request body must be a JSON object"
		}
		return http.StatusBadRequest, fmt.Sprintf("%s must be a %s", wrongType.Field, jsonKindName(wrongType.Type))
	case strings.HasPrefix(err.Error(), "json: unknown field "):
		field := strings.Trim(strings.TrimPrefix(err.Error(), "json: unknown field "), `"`)
		return http.StatusBadRequest, "unknown field " + field
	default:
		return http.StatusBadRequest, "request body is not valid JSON"
	}
}

func jsonKindName(kind reflect.Type) string {
	switch kind.Kind() {
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		return "whole number"
	case reflect.String:
		return "string"
	default:
		return "different type"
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
