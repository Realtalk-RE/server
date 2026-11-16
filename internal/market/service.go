package market

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"time"
)

const (
	// rentTTL is how long one download answers every request. Zillow
	// publishes ZORI once a month, so twice a day is already generous.
	rentTTL = 12 * time.Hour
	// retryAfter keeps a Zillow outage from turning into a download per
	// request: a failed fetch isn't tried again for this long.
	retryAfter = 10 * time.Minute

	// DefaultMonths and MaxMonths bound how much history one request gets.
	DefaultMonths = 12
	MaxMonths     = 120
)

var (
	// ErrUnknownMarket is a market code outside Markets.
	ErrUnknownMarket = errors.New("unknown market")
	// ErrNoData means the source has nothing for the market (yet, or the
	// download failed before any success).
	ErrNoData = errors.New("no market data")
)

// MarketService answers rent trends from an in-memory copy of the source,
// refreshed at most once per rentTTL however many visitors ask.
type MarketService struct {
	source RentSource
	now    func() time.Time

	mu        sync.Mutex
	rents     map[string][]Point
	fetchedAt time.Time
	failedAt  time.Time
}

// NewMarketService returns a service backed by source.
func NewMarketService(source RentSource) *MarketService {
	return &MarketService{source: source, now: time.Now}
}

// ParseCode turns a code from a request into a known Market.
func ParseCode(value string) (Market, error) {
	market, ok := Markets[Code(strings.ToUpper(strings.TrimSpace(value)))]
	if !ok {
		return Market{}, ErrUnknownMarket
	}
	return market, nil
}

// ClampMonths keeps a requested history length within 2..MaxMonths, using
// DefaultMonths for zero or less. A line needs at least two points.
func ClampMonths(months int) int {
	switch {
	case months <= 0:
		return DefaultMonths
	case months < 2:
		return 2
	case months > MaxMonths:
		return MaxMonths
	default:
		return months
	}
}

// RentTrend returns market's last `months` months of median rent (plus the
// month before them, so the first month has something to change from).
func (service *MarketService) RentTrend(ctx context.Context, market Market, months int) (RentTrend, error) {
	rents := service.load(ctx)
	points := lastPoints(rents[market.Region], ClampMonths(months)+1)
	if len(points) < 2 {
		return RentTrend{}, ErrNoData
	}
	return RentTrend{Market: market, Points: points}, nil
}

// Series returns market's full monthly series, oldest first (nil when the
// source has none yet).
func (service *MarketService) Series(ctx context.Context, market Market) []Point {
	return service.load(ctx)[market.Region]
}

// Warm downloads the data once at startup so the first visitor doesn't wait
// on Zillow.
func (service *MarketService) Warm(ctx context.Context) {
	_ = service.load(ctx)
}

// load returns the cached rents, refreshing them when stale. A failed
// refresh is logged and the last good copy (if any) keeps being served.
func (service *MarketService) load(ctx context.Context) map[string][]Point {
	service.mu.Lock()
	defer service.mu.Unlock()

	now := service.now()
	fresh := !service.fetchedAt.IsZero() && now.Sub(service.fetchedAt) < rentTTL
	backingOff := !service.failedAt.IsZero() && now.Sub(service.failedAt) < retryAfter
	if fresh || backingOff {
		return service.rents
	}

	rents, err := service.source.MetroRents(ctx)
	if err != nil {
		service.failedAt = now
		slog.Error("Download market rents", "error", fmt.Errorf("zillow: %w", err))
		return service.rents
	}
	service.rents = rents
	service.fetchedAt = now
	service.failedAt = time.Time{}
	return service.rents
}

// lastPoints returns the final n points (all of them if there are fewer).
func lastPoints(points []Point, n int) []Point {
	if len(points) <= n {
		return points
	}
	return points[len(points)-n:]
}
