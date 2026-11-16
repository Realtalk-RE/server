package market

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

type fixedSeries map[string][]Point

func (series fixedSeries) Series(ctx context.Context, market Market) []Point {
	return series[market.Region]
}

func month(year int, m time.Month) time.Time { return time.Date(year, m, 1, 0, 0, 0, 0, time.UTC) }

func TestDefaultProfilesCoverTheMenu(t *testing.T) {
	profiles, err := DefaultProfiles()
	if err != nil {
		t.Fatal(err)
	}
	seen := map[Code]bool{}
	for _, profile := range profiles {
		seen[profile.Code] = true
		if profile.Plain == "" {
			t.Errorf("%s has no plain-English read", profile.Code)
		}
	}
	for _, code := range []Code{"PHX", "AUS", "DFW", "IND", "LAS"} {
		if !seen[code] {
			t.Errorf("no profile for %s", code)
		}
	}
}

func TestProfileUsesLatestMonthsAndYearOverYear(t *testing.T) {
	rents := fixedSeries{"Phoenix, AZ": {
		{Month: month(2025, 9), Value: 2000},
		{Month: month(2026, 8), Value: 2050},
		{Month: month(2026, 9), Value: 2062},
	}}
	values := fixedSeries{"Phoenix, AZ": {{Month: month(2026, 9), Value: 438123.4}}}
	tax := 0.62
	service := NewProfileService([]ProfileText{
		{Code: "PHX", Plain: "Read.", PropertyTaxRate: &tax, PropertyTaxSource: "Maricopa County Assessor"},
		{Code: "LAS", Plain: "No data yet."},
	}, rents, values)

	profile, err := service.Profile(context.Background(), "PHX")
	if err != nil {
		t.Fatal(err)
	}
	view := toProfileView(profile)
	if view.MedianRent == nil || *view.MedianRent != 2062 || view.RentMonth != "2026-09" {
		t.Fatalf("rent = %v %q", view.MedianRent, view.RentMonth)
	}
	if view.RentGrowth1y == nil || *view.RentGrowth1y != 3.1 {
		t.Fatalf("growth = %v, want 3.1", view.RentGrowth1y)
	}
	if view.MedianPrice == nil || *view.MedianPrice != 438123 {
		t.Fatalf("price = %v", view.MedianPrice)
	}
	if len(view.Sources) != 3 || view.CrimePer1000 != nil {
		t.Fatalf("sources = %+v crime = %v", view.Sources, view.CrimePer1000)
	}

	empty := toProfileView(service.Profiles(context.Background())[1])
	if empty.MedianRent != nil || empty.MedianPrice != nil || empty.RentGrowth1y != nil || len(empty.Sources) != 0 {
		t.Fatalf("a market with no data should show none: %+v", empty)
	}
}

func TestYearOverYearNeedsTheMonthAYearAgo(t *testing.T) {
	if got := yearOverYear([]Point{{Month: month(2026, 3), Value: 1}, {Month: month(2026, 9), Value: 2}}); got != nil {
		t.Fatalf("got %v, want nil", *got)
	}
}

func TestProfileRoutes(t *testing.T) {
	service := NewProfileService([]ProfileText{{Code: "PHX", Plain: "Read."}}, fixedSeries{}, fixedSeries{})
	handler := NewProfileHandler(service)
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/v1/markets", handler.List)
	mux.HandleFunc("GET /api/v1/markets/{code}", handler.Get)

	response := httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/markets/phx", nil))
	var body struct {
		Market profileView `json:"market"`
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil || body.Market.Name != "Phoenix" {
		t.Fatalf("status %d body %+v err %v", response.Code, body, err)
	}
	for _, code := range []string{"NYC", "AUS"} { // unknown, and known but unprofiled
		response = httptest.NewRecorder()
		mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/markets/"+code, nil))
		if response.Code != http.StatusNotFound {
			t.Fatalf("%s status = %d, want 404", code, response.Code)
		}
	}
}
