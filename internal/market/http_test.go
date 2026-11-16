package market

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

type fakeTrender struct {
	trend RentTrend
	err   error
}

func (fake *fakeTrender) RentTrend(_ context.Context, market Market, _ int) (RentTrend, error) {
	fake.trend.Market = market
	return fake.trend, fake.err
}

func TestRentRoute(t *testing.T) {
	september := time.Date(2026, 9, 1, 0, 0, 0, 0, time.UTC)
	cases := []struct {
		name string
		path string
		err  error
		want int
	}{
		{"known market", "/api/v1/markets/phx/rent", nil, http.StatusOK},
		{"unknown market", "/api/v1/markets/nyc/rent", nil, http.StatusNotFound},
		{"no data yet", "/api/v1/markets/PHX/rent", ErrNoData, http.StatusServiceUnavailable},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			handler := NewHTTPHandler(&fakeTrender{
				trend: RentTrend{Points: []Point{{Month: september, Value: 2140.6}}},
				err:   tc.err,
			})
			mux := http.NewServeMux()
			mux.HandleFunc("GET /api/v1/markets/{code}/rent", handler.Rent)
			response := httptest.NewRecorder()
			mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, tc.path, nil))
			if response.Code != tc.want {
				t.Fatalf("expected %d, got %d", tc.want, response.Code)
			}
			if tc.want != http.StatusOK {
				return
			}
			var body rentTrendView
			if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
				t.Fatal(err)
			}
			if body.Market != "PHX" || body.Points[0].Month != "2026-09" || body.Points[0].Value != 2141 {
				t.Fatalf("unexpected body %+v", body)
			}
		})
	}
}
