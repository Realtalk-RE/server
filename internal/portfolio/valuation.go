package portfolio

import (
	"context"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/market"
)

const (
	sourceMember       = "member"
	sourceZillowValues = "zillow-zhvi"
	defaultHistory     = 12
	maxHistoryMonths   = 60
)

type HistoryPoint struct {
	Date  time.Time
	Value int
}

type ValueSeries interface {
	Series(ctx context.Context, m market.Market) []market.Point
}

func monthStart(t time.Time) time.Time {
	t = t.UTC()
	return time.Date(t.Year(), t.Month(), 1, 0, 0, 0, 0, time.UTC)
}

func indexAt(points []market.Point, at time.Time) float64 {
	if len(points) == 0 {
		return 0
	}
	month := monthStart(at)
	found := points[0].Value
	for _, point := range points {
		if point.Month.After(month) {
			break
		}
		found = point.Value
	}
	return found
}

func Estimate(points []market.Point, anchorValue int, anchorAt, at time.Time) (int, bool) {
	from := indexAt(points, anchorAt)
	to := indexAt(points, at)
	if anchorValue <= 0 || from <= 0 || to <= 0 {
		return 0, false
	}
	return int(float64(anchorValue)*to/from + 0.5), true
}

func History(points []market.Point, anchorValue int, anchorAt, from, to time.Time) []HistoryPoint {
	var history []HistoryPoint
	for month := monthStart(from); month.Before(monthStart(to)); month = month.AddDate(0, 1, 0) {
		value, ok := Estimate(points, anchorValue, anchorAt, month)
		if !ok {
			return nil
		}
		history = append(history, HistoryPoint{Date: month, Value: value})
	}
	value, ok := Estimate(points, anchorValue, anchorAt, to)
	if !ok {
		return nil
	}
	return append(history, HistoryPoint{Date: to.UTC().Truncate(24 * time.Hour), Value: value})
}

func (property Property) anchor() (int, time.Time, bool) {
	if property.CurrentValue > 0 {
		at := property.ValueAsOf
		if at.IsZero() {
			at = property.UpdatedAt
		}
		return property.CurrentValue, at, true
	}
	if property.PurchasePrice > 0 && !property.PurchasedOn.IsZero() {
		return property.PurchasePrice, property.PurchasedOn, true
	}
	return 0, time.Time{}, false
}

func (property Property) historyStart(now time.Time) time.Time {
	earliest := now.AddDate(0, -maxHistoryMonths, 0)
	if property.PurchasedOn.IsZero() {
		return now.AddDate(0, -defaultHistory, 0)
	}
	if property.PurchasedOn.Before(earliest) {
		return earliest
	}
	return property.PurchasedOn
}

func (property Property) valued(points []market.Point, now time.Time) Property {
	property.ValueSource = sourceMember
	anchorValue, anchorAt, ok := property.anchor()
	if !ok {
		return property
	}
	current, ok := Estimate(points, anchorValue, anchorAt, now)
	if !ok {
		return property
	}
	property.EstimatedValue = current
	property.ValueSource = sourceZillowValues
	property.History = History(points, anchorValue, anchorAt, property.historyStart(now), now)
	return property
}

func (service *Service) valuedProperties(ctx context.Context, properties []Property) []Property {
	if service.values == nil {
		return properties
	}
	now := service.now()
	series := map[string][]market.Point{}
	out := make([]Property, len(properties))
	for i, property := range properties {
		code := property.Market
		m, known := market.Markets[market.Code(code)]
		if code == "" || !known {
			property.ValueSource = sourceMember
			out[i] = property
			continue
		}
		points, cached := series[code]
		if !cached {
			points = service.values.Series(ctx, m)
			series[code] = points
		}
		out[i] = property.valued(points, now)
	}
	return out
}
