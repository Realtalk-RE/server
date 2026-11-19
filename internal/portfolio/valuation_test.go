package portfolio

import (
	"context"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/market"
	"github.com/google/uuid"
)

func month(year int, m time.Month) time.Time { return time.Date(year, m, 1, 0, 0, 0, 0, time.UTC) }

func rising() []market.Point {
	return []market.Point{
		{Month: month(2025, 1), Value: 400000},
		{Month: month(2025, 7), Value: 420000},
		{Month: month(2026, 1), Value: 440000},
	}
}

type fakeSeries map[string][]market.Point

func (f fakeSeries) Series(_ context.Context, m market.Market) []market.Point { return f[m.Region] }

func TestEstimateMovesTheValueWithTheMarket(t *testing.T) {
	got, ok := Estimate(rising(), 300000, month(2025, 1), month(2026, 1))
	if !ok || got != 330000 {
		t.Fatalf("estimate = %d, %v; want 330000", got, ok)
	}
}

func TestEstimateHoldsTheLastIndexAfterTheSeriesEnds(t *testing.T) {
	got, _ := Estimate(rising(), 300000, month(2025, 1), month(2027, 6))
	if got != 330000 {
		t.Fatalf("estimate = %d; want 330000", got)
	}
}

func TestEstimateUsesTheFirstIndexBeforeTheSeriesStarts(t *testing.T) {
	got, _ := Estimate(rising(), 300000, month(2020, 1), month(2025, 7))
	if got != 315000 {
		t.Fatalf("estimate = %d; want 315000", got)
	}
}

func TestEstimateNeedsAnAnchorAndASeries(t *testing.T) {
	if _, ok := Estimate(nil, 300000, month(2025, 1), month(2026, 1)); ok {
		t.Fatal("no series should not estimate")
	}
	if _, ok := Estimate(rising(), 0, month(2025, 1), month(2026, 1)); ok {
		t.Fatal("no anchor value should not estimate")
	}
}

func TestHistoryRunsMonthlyAndEndsOnToday(t *testing.T) {
	to := time.Date(2025, 9, 15, 0, 0, 0, 0, time.UTC)
	got := History(rising(), 300000, month(2025, 1), month(2025, 6), to)
	if len(got) != 4 {
		t.Fatalf("points = %d; want 4 (Jun, Jul, Aug, today)", len(got))
	}
	if got[0].Value != 300000 || got[1].Value != 315000 {
		t.Fatalf("values = %v", got)
	}
	if !got[3].Date.Equal(to) {
		t.Fatalf("last date = %v; want %v", got[3].Date, to)
	}
}

func TestListFillsEstimatedValueAndHistoryForAMarketWithData(t *testing.T) {
	store := newMemoryStore()
	now := time.Date(2026, 3, 10, 0, 0, 0, 0, time.UTC)
	service := NewService(store).WithValues(fakeSeries{"Phoenix, AZ": rising()})
	service.now = func() time.Time { return now }
	owner := uuid.New()
	input := duplex()
	input.Market = "PHX"
	input.CurrentValue = 300000
	input.PurchasedOn = month(2025, 7)
	property, err := service.Add(context.Background(), owner, input)
	if err != nil {
		t.Fatal(err)
	}
	property.ValueAsOf = month(2025, 1)
	store.rows[owner][property.ID] = property

	properties, summary, err := service.List(context.Background(), owner)
	if err != nil {
		t.Fatal(err)
	}
	got := properties[0]
	if got.Value() != 330000 || got.ValueSource != "zillow-zhvi" {
		t.Fatalf("value = %d source = %q", got.Value(), got.ValueSource)
	}
	if len(got.History) < 8 || summary.Value != 330000 {
		t.Fatalf("history = %d, summary value = %d", len(got.History), summary.Value)
	}
}

func TestListKeepsTheMemberValueWhenTheMarketHasNoData(t *testing.T) {
	store := newMemoryStore()
	service := NewService(store).WithValues(fakeSeries{})
	owner := uuid.New()
	input := duplex()
	input.Market = "PHX"
	input.CurrentValue = 300000
	if _, err := service.Add(context.Background(), owner, input); err != nil {
		t.Fatal(err)
	}
	properties, _, _ := service.List(context.Background(), owner)
	if properties[0].Value() != 300000 || properties[0].ValueSource != "member" || len(properties[0].History) != 0 {
		t.Fatalf("got %+v", properties[0])
	}
}

func TestListKeepsTheMemberValueWithoutAMarket(t *testing.T) {
	store := newMemoryStore()
	service := NewService(store).WithValues(fakeSeries{"Phoenix, AZ": rising()})
	owner := uuid.New()
	input := duplex()
	input.Market = ""
	input.CurrentValue = 300000
	_, _ = service.Add(context.Background(), owner, input)
	properties, _, _ := service.List(context.Background(), owner)
	if properties[0].ValueSource != "member" {
		t.Fatalf("source = %q", properties[0].ValueSource)
	}
}

func TestEditResetsValueAsOfOnlyWhenTheValueChanges(t *testing.T) {
	store := newMemoryStore()
	service := NewService(store)
	first := time.Date(2026, 1, 5, 0, 0, 0, 0, time.UTC)
	later := time.Date(2026, 4, 9, 0, 0, 0, 0, time.UTC)
	service.now = func() time.Time { return first }
	owner := uuid.New()
	input := duplex()
	input.CurrentValue = 300000
	property, _ := service.Add(context.Background(), owner, input)

	service.now = func() time.Time { return later }
	same, _ := service.Edit(context.Background(), owner, property.ID, input)
	if !same.ValueAsOf.Equal(first) {
		t.Fatalf("unchanged value moved as-of to %v", same.ValueAsOf)
	}
	input.CurrentValue = 310000
	changed, _ := service.Edit(context.Background(), owner, property.ID, input)
	if !changed.ValueAsOf.Equal(later) {
		t.Fatalf("changed value as-of = %v; want %v", changed.ValueAsOf, later)
	}
}

func TestHTTPRejectsABadPurchaseDate(t *testing.T) {
	service := NewService(newMemoryStore())
	rec := serve(t, service, uuid.New(), "POST", "/api/v1/portfolio", `{"name":"A","city":"Mesa","type":"duplex","units":2,"purchased_on":"March"}`)
	if rec.Code != 400 {
		t.Fatalf("status = %d; want 400", rec.Code)
	}
}
