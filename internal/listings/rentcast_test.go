package listings

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
)

const saleListingsJSON = `[
  {
    "id": "12-Main-St,-Mesa,-AZ-85201",
    "formattedAddress": "12 Main St, Mesa, AZ 85201",
    "addressLine1": "12 Main St",
    "city": "Mesa", "state": "AZ", "zipCode": "85201",
    "latitude": 33.41, "longitude": -111.83,
    "propertyType": "Single Family",
    "bedrooms": 3, "bathrooms": 2, "squareFootage": 1450, "lotSize": 9148,
    "price": 412500,
    "listedDate": "2026-11-01T00:00:00.000Z",
    "listingAgent": {"name": "Pat Agent"},
    "listingOffice": {"name": "Desert Realty"},
    "history": {
      "2026-11-01": {"event": "Sale Listing", "price": 425000, "listedDate": "2026-11-01T00:00:00.000Z"}
    }
  },
  {"id": "no-price", "formattedAddress": "x", "latitude": 33.4, "longitude": -111.8, "price": 0},
  {"id": "no-coords", "formattedAddress": "y", "price": 100000}
]`

func TestRentCastSaleListings(t *testing.T) {
	var gotKey, gotPath string
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotKey = r.Header.Get("X-Api-Key")
		gotPath = r.URL.Path + "?" + r.URL.RawQuery
		_, _ = w.Write([]byte(saleListingsJSON))
	}))
	defer server.Close()

	source := NewRentCastSource(Config{APIKey: "test-key"})
	source.baseURL = server.URL

	listings, err := source.SaleListings(context.Background(), Markets["PHX"], 50)
	if err != nil {
		t.Fatal(err)
	}
	if gotKey != "test-key" {
		t.Fatalf("X-Api-Key = %q", gotKey)
	}
	if want := "/listings/sale?latitude=33.415200&limit=50&longitude=-111.831500&radius=2.8&status=Active"; gotPath != want {
		t.Fatalf("path = %q, want %q", gotPath, want)
	}
	if len(listings) != 1 {
		t.Fatalf("listings = %d, want 1 (no-price and no-coords skipped)", len(listings))
	}
	got := listings[0]
	if got.Title != "12 Main St" || got.Price != 412500 || got.OriginalPrice != 425000 || got.Bedrooms != 3 ||
		got.SquareFeet != 1450 || got.Market != "PHX" || got.Source != SourceRentCast {
		t.Fatalf("listing = %+v", got)
	}
	if got.ListingURL != "https://www.zillow.com/homes/12-Main-St,-Mesa,-AZ-85201_rb/" || got.ListingSite != "Zillow" {
		t.Fatalf("link = %q (%q)", got.ListingURL, got.ListingSite)
	}
	if got.PostedBy.Name != "Pat Agent" || got.PostedBy.Meta != "Desert Realty" {
		t.Fatalf("posted by = %+v", got.PostedBy)
	}
	if got.ListedAt.IsZero() {
		t.Fatal("ListedAt should parse")
	}
}

func TestRentCastErrors(t *testing.T) {
	status := http.StatusNotFound
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(status)
	}))
	defer server.Close()
	source := NewRentCastSource(Config{APIKey: "k"})
	source.baseURL = server.URL

	if _, err := source.SaleListing(context.Background(), "missing"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("404: err = %v, want ErrNotFound", err)
	}
	status = http.StatusTooManyRequests
	if _, err := source.SaleListings(context.Background(), Markets["PHX"], 5); err == nil {
		t.Fatal("429 should be an error")
	}
}

func TestRentCastRentEstimate(t *testing.T) {
	var gotQuery string
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotQuery = r.URL.RawQuery
		_, _ = w.Write([]byte(`{"rent": 2449.6, "rentRangeLow": 2100, "rentRangeHigh": 2800}`))
	}))
	defer server.Close()
	source := NewRentCastSource(Config{APIKey: "k"})
	source.baseURL = server.URL

	rent, err := source.RentEstimate(context.Background(), Listing{
		Address: "12 Main St, Mesa, AZ 85201", PropertyType: "Single Family", Bedrooms: 3, Bathrooms: 2, SquareFeet: 1450,
	})
	if err != nil {
		t.Fatal(err)
	}
	if rent != 2450 {
		t.Fatalf("rent = %d, want 2450", rent)
	}
	if want := "address=12+Main+St%2C+Mesa%2C+AZ+85201&bathrooms=2&bedrooms=3&propertyType=Single+Family&squareFootage=1450"; gotQuery != want {
		t.Fatalf("query = %q, want %q", gotQuery, want)
	}
}

func TestNoKeyMeansNoSource(t *testing.T) {
	if NewRentCastSource(Config{}) != nil {
		t.Fatal("no key should mean no source")
	}
}
