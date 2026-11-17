package listings

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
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
	mux.HandleFunc("GET /api/v1/listings/lookup", handler.Lookup)
	mux.HandleFunc("GET /api/v1/listings/{id}/photo", handler.Photo)
	return mux
}

type fakePhotos struct{ objects map[string]string }

func (photos fakePhotos) GetObject(ctx context.Context, key string) (io.ReadCloser, uploads.ContentType, error) {
	body, ok := photos.objects[key]
	if !ok {
		return nil, "", uploads.ErrImageNotFound
	}
	return io.NopCloser(strings.NewReader(body)), uploads.ContentTypeJPEG, nil
}

func TestPhotoEndpointServesTheListingsPhoto(t *testing.T) {
	id := uuid.New()
	store := &fakeStore{listings: []Listing{{ID: id.String(), Source: SourceMember, Market: "PHX", ImageKey: "users/a/b.jpg"}}}
	handler := NewHTTPHandler(NewService(nil, store))
	handler.EnablePhotos(fakePhotos{objects: map[string]string{"users/a/b.jpg": "jpeg-bytes"}})
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/v1/listings/{id}", handler.Get)
	mux.HandleFunc("GET /api/v1/listings/{id}/photo", handler.Photo)

	response := httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/listings/"+id.String()+"/photo", nil))
	if response.Code != http.StatusOK || response.Body.String() != "jpeg-bytes" || response.Header().Get("Content-Type") != "image/jpeg" {
		t.Fatalf("status = %d type = %q body = %q", response.Code, response.Header().Get("Content-Type"), response.Body)
	}

	response = httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/listings/"+id.String(), nil))
	var body struct {
		Listing listingView `json:"listing"`
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if body.Listing.ImageURL != "/api/v1/listings/"+id.String()+"/photo" {
		t.Fatalf("image_url = %q", body.Listing.ImageURL)
	}
}

func TestPhotoEndpointWithoutStorage(t *testing.T) {
	id := uuid.New()
	store := &fakeStore{listings: []Listing{{ID: id.String(), ImageKey: "users/a/b.jpg"}}}
	mux := newTestMux(NewService(nil, store))
	response := httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/listings/"+id.String()+"/photo", nil))
	if response.Code != http.StatusNotFound {
		t.Fatalf("status = %d", response.Code)
	}
}

func TestLookupEndpoint(t *testing.T) {
	sale := &fakeSale{byAddress: map[string]Listing{"1234 E Main St, Mesa, AZ 85201": mesaLookupFixture()}}
	mux := newTestMux(NewService(sale, &fakeStore{}))
	target := "/api/v1/listings/lookup?q=" + url.QueryEscape("1234 E Main St, Mesa, AZ 85201")

	response := httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, target, nil))
	if response.Code != http.StatusUnauthorized {
		t.Fatalf("signed-out status = %d", response.Code)
	}

	request := httptest.NewRequest(http.MethodGet, target, nil)
	request = request.WithContext(accounts.WithUserID(context.Background(), uuid.New()))
	response = httptest.NewRecorder()
	mux.ServeHTTP(response, request)
	if response.Code != http.StatusOK {
		t.Fatalf("status = %d: %s", response.Code, response.Body)
	}
	var body struct {
		Property propertyDraftView `json:"property"`
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if body.Property.Market != "PHX" || body.Property.Price != 412500 || body.Property.Latitude == 0 {
		t.Fatalf("property = %+v", body.Property)
	}

	request = httptest.NewRequest(http.MethodGet, "/api/v1/listings/lookup?q=", nil)
	request = request.WithContext(accounts.WithUserID(context.Background(), uuid.New()))
	response = httptest.NewRecorder()
	mux.ServeHTTP(response, request)
	if response.Code != http.StatusBadRequest {
		t.Fatalf("empty query status = %d", response.Code)
	}
}

func TestLookupEndpointWithoutRentCast(t *testing.T) {
	mux := newTestMux(NewService(nil, &fakeStore{}))
	request := httptest.NewRequest(http.MethodGet, "/api/v1/listings/lookup?q=12+Main+St", nil)
	request = request.WithContext(accounts.WithUserID(context.Background(), uuid.New()))
	response := httptest.NewRecorder()
	mux.ServeHTTP(response, request)
	if response.Code != http.StatusServiceUnavailable {
		t.Fatalf("status = %d", response.Code)
	}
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
