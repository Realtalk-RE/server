package market

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"math"
	"net/http"
	"strconv"
)

// RentTrender is what the market routes need. MarketService satisfies it.
type RentTrender interface {
	RentTrend(ctx context.Context, market Market, months int) (RentTrend, error)
}

// HTTPHandler owns the market data routes.
type HTTPHandler struct {
	market RentTrender
}

// NewHTTPHandler returns a handler backed by market.
func NewHTTPHandler(market RentTrender) *HTTPHandler {
	return &HTTPHandler{market: market}
}

type pointView struct {
	Month string  `json:"month"` // "2026-09"
	Value float64 `json:"value"` // whole dollars
}

type rentTrendView struct {
	Market    string      `json:"market"`
	Name      string      `json:"name"`
	Metric    string      `json:"metric"`
	Source    string      `json:"source"`
	SourceURL string      `json:"source_url"`
	Points    []pointView `json:"points"`
}

// Rent handles GET /api/v1/markets/{code}/rent?months=12. Public, like the
// article feed: the home page chart is shown signed out.
func (handler *HTTPHandler) Rent(w http.ResponseWriter, r *http.Request) {
	market, err := ParseCode(r.PathValue("code"))
	if err != nil {
		writeMarketError(w, http.StatusNotFound, "unknown market")
		return
	}
	months, _ := strconv.Atoi(r.URL.Query().Get("months"))

	trend, err := handler.market.RentTrend(r.Context(), market, months)
	if errors.Is(err, ErrNoData) {
		writeMarketError(w, http.StatusServiceUnavailable, "market data is not available right now")
		return
	}
	if err != nil {
		slog.Error("Rent trend", "market", market.Code, "error", err)
		writeMarketError(w, http.StatusInternalServerError, "could not load market data")
		return
	}

	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "public, max-age=3600")
	_ = json.NewEncoder(w).Encode(toRentTrendView(trend))
}

func toRentTrendView(trend RentTrend) rentTrendView {
	points := make([]pointView, 0, len(trend.Points))
	for _, point := range trend.Points {
		points = append(points, pointView{Month: point.Month.Format("2006-01"), Value: math.Round(point.Value)})
	}
	return rentTrendView{
		Market:    string(trend.Market.Code),
		Name:      trend.Market.Name,
		Metric:    "Median rent",
		Source:    "Zillow Observed Rent Index",
		SourceURL: "https://www.zillow.com/research/data/",
		Points:    points,
	}
}

func writeMarketError(w http.ResponseWriter, status int, message string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": message})
}
