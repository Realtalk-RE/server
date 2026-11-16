package market

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"
)

const sampleZORI = `RegionID,SizeRank,RegionName,RegionType,StateName,2026-07-31,2026-08-31,2026-09-30
1,0,"Phoenix, AZ",msa,AZ,2100.4,,2140.6
2,1,"Austin, TX",msa,TX,2050,2040,2030
`

func TestParseZORI(t *testing.T) {
	rents, err := parseZORI(strings.NewReader(sampleZORI))
	if err != nil {
		t.Fatal(err)
	}
	phoenix := rents["Phoenix, AZ"]
	if len(phoenix) != 2 {
		t.Fatalf("expected the empty month skipped, got %v", phoenix)
	}
	if !phoenix[1].Month.Equal(time.Date(2026, 9, 1, 0, 0, 0, 0, time.UTC)) || phoenix[1].Value != 2140.6 {
		t.Fatalf("unexpected last point %+v", phoenix[1])
	}
	if len(rents["Austin, TX"]) != 3 {
		t.Fatalf("expected three Austin months, got %v", rents["Austin, TX"])
	}
}

func TestParseZORIRejectsOtherFiles(t *testing.T) {
	if _, err := parseZORI(strings.NewReader("a,b\n1,2\n")); err == nil {
		t.Fatal("expected an error for a file that isn't ZORI")
	}
}

type fakeSource struct {
	calls int
	err   error
}

func (fake *fakeSource) MetroRents(_ context.Context) (map[string][]Point, error) {
	fake.calls++
	if fake.err != nil {
		return nil, fake.err
	}
	return parseZORI(strings.NewReader(sampleZORI))
}

func TestRentTrendCachesAndBacksOff(t *testing.T) {
	source := &fakeSource{}
	service := NewMarketService(source)
	now := time.Date(2026, 11, 12, 0, 0, 0, 0, time.UTC)
	service.now = func() time.Time { return now }
	austin := Markets["AUS"]

	trend, err := service.RentTrend(context.Background(), austin, 1)
	if err != nil || len(trend.Points) != 3 {
		t.Fatalf("expected 3 points, got %v, %v", trend.Points, err)
	}
	_, _ = service.RentTrend(context.Background(), austin, 12)
	if source.calls != 1 {
		t.Fatalf("expected one download inside the TTL, got %d", source.calls)
	}

	// Stale, and Zillow is down: the last good copy keeps serving.
	now = now.Add(rentTTL + time.Minute)
	source.err = errors.New("down")
	if _, err := service.RentTrend(context.Background(), austin, 12); err != nil {
		t.Fatalf("expected the cached copy, got %v", err)
	}
	// Inside the back-off window, no new download is attempted.
	_, _ = service.RentTrend(context.Background(), austin, 12)
	if source.calls != 2 {
		t.Fatalf("expected one retry, got %d calls", source.calls)
	}
}

func TestRentTrendWithoutData(t *testing.T) {
	service := NewMarketService(&fakeSource{err: errors.New("down")})
	if _, err := service.RentTrend(context.Background(), Markets["PHX"], 12); !errors.Is(err, ErrNoData) {
		t.Fatalf("expected ErrNoData, got %v", err)
	}
}

func TestParseCodeAndClamp(t *testing.T) {
	if market, err := ParseCode(" phx "); err != nil || market.Name != "Phoenix" {
		t.Fatalf("unexpected %v, %v", market, err)
	}
	if _, err := ParseCode("NYC"); !errors.Is(err, ErrUnknownMarket) {
		t.Fatalf("expected ErrUnknownMarket, got %v", err)
	}
	for in, want := range map[int]int{0: DefaultMonths, 1: 2, 24: 24, 9999: MaxMonths} {
		if got := ClampMonths(in); got != want {
			t.Fatalf("ClampMonths(%d) = %d, want %d", in, got, want)
		}
	}
}
