package listings

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

func newTestMux(service *Service) *http.ServeMux {
	handler := NewHTTPHandler(service)
	handler.now = func() time.Time { return time.Date(2026, 11, 15, 0, 0, 0, 0, time.UTC) }
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/v1/listings", handler.List)
	mux.HandleFunc("GET /api/v1/listings/{id}", handler.Get)
	mux.HandleFunc("POST /api/v1/listings", handler.Create)
	mux.HandleFunc("DELETE /api/v1/listings/{id}", handler.Delete)
	return mux
}

func TestListEndpoint(t *testing.T) {
	sale := &fakeSale{listings: []Listing{{
		ID: "rc-1", Source: SourceRentCast, Market: "PHX", Title: "12 Main St", Price: 412500,
		ListedAt: time.Date(2026, 11, 1, 0, 0, 0, 0, time.UTC), ListingURL: "https://www.zillow.com/homes/x_rb/", ListingSite: "Zillow",
	}}}
	mux := newTestMux(NewService(sale, &fakeStore{}))

	response := httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/listings?market=phx", nil))
	if response.Code != http.StatusOK {
		t.Fatalf("status = %d: %s", response.Code, response.Body)
	}
	var body struct {
		Market   string        `json:"market"`
		Listings []listingView `json:"listings"`
		Sources  []sourceView  `json:"sources"`
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if body.Market != "PHX" || len(body.Listings) != 1 || len(body.Sources) != 2 {
		t.Fatalf("body = %+v", body)
	}
	got := body.Listings[0]
	if got.DaysListed != 14 || got.ListingURL == "" || got.ListingSite != "Zillow" || got.Source != SourceRentCast {
		t.Fatalf("listing = %+v", got)
	}

	response = httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/listings?market=NYC", nil))
	if response.Code != http.StatusNotFound {
		t.Fatalf("unknown market status = %d", response.Code)
	}
}

func TestGetEndpointNotFound(t *testing.T) {
	mux := newTestMux(NewService(nil, &fakeStore{}))
	response := httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/listings/"+uuid.NewString(), nil))
	if response.Code != http.StatusNotFound {
		t.Fatalf("status = %d", response.Code)
	}
}

func TestCreateEndpoint(t *testing.T) {
	store := &fakeStore{}
	mux := newTestMux(NewService(nil, store))
	body, _ := json.Marshal(map[string]any{
		"market": "PHX", "title": "3/2 ranch", "address": "12 Main St", "city": "Mesa", "state": "AZ",
		"latitude": 33.41, "longitude": -111.83, "price": 412500, "property_type": "Single Family",
		"listing_url": "https://www.zillow.com/homedetails/1",
	})

	// Signed out.
	response := httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodPost, "/api/v1/listings", strings.NewReader(string(body))))
	if response.Code != http.StatusUnauthorized {
		t.Fatalf("signed-out status = %d", response.Code)
	}

	request := httptest.NewRequest(http.MethodPost, "/api/v1/listings", strings.NewReader(string(body)))
	request = request.WithContext(accounts.WithUserID(context.Background(), uuid.New()))
	response = httptest.NewRecorder()
	mux.ServeHTTP(response, request)
	if response.Code != http.StatusCreated {
		t.Fatalf("status = %d: %s", response.Code, response.Body)
	}
	if len(store.created) != 1 {
		t.Fatal("listing not stored")
	}

	bad := httptest.NewRequest(http.MethodPost, "/api/v1/listings", strings.NewReader(`{"market":"PHX","price":-1}`))
	bad = bad.WithContext(accounts.WithUserID(context.Background(), uuid.New()))
	response = httptest.NewRecorder()
	mux.ServeHTTP(response, bad)
	if response.Code != http.StatusBadRequest {
		t.Fatalf("invalid status = %d", response.Code)
	}
}
