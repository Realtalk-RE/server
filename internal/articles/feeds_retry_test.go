package articles

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestFetchRetriesOnceAfterRateLimit(t *testing.T) {
	var requests atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if requests.Add(1) == 1 {
			w.Header().Set("Retry-After", "0")
			w.WriteHeader(http.StatusTooManyRequests)
			return
		}
		w.Header().Set("Content-Type", "application/rss+xml")
		_, _ = w.Write([]byte(`<rss version="2.0"><channel><title>t</title><item><title>Story</title><link>https://example.test/a</link><pubDate>Mon, 16 Nov 2026 10:00:00 GMT</pubDate></item></channel></rss>`))
	}))
	t.Cleanup(server.Close)

	if _, err := NewRSSAtomFetcher().FetchItems(context.Background(), server.URL); err != nil {
		t.Fatalf("expected the retry to succeed, got %v", err)
	}
	if got := requests.Load(); got != 2 {
		t.Fatalf("requests = %d, want 2", got)
	}
}

func TestFetchGivesUpAfterSecondRateLimit(t *testing.T) {
	var requests atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		requests.Add(1)
		w.Header().Set("Retry-After", "0")
		w.WriteHeader(http.StatusTooManyRequests)
	}))
	t.Cleanup(server.Close)

	if _, err := NewRSSAtomFetcher().FetchItems(context.Background(), server.URL); err == nil {
		t.Fatal("expected an error after two rate limits")
	}
	if got := requests.Load(); got != 2 {
		t.Fatalf("requests = %d, want 2", got)
	}
}

func TestRateLimitWaitHonoursRetryAfterWithinBounds(t *testing.T) {
	cases := map[string]time.Duration{
		"":     defaultRateLimitWait,
		"soon": defaultRateLimitWait,
		"-4":   defaultRateLimitWait,
		"3":    3 * time.Second,
		"600":  maxRateLimitWait,
		" 2 ":  2 * time.Second,
	}
	for header, want := range cases {
		if got := rateLimitWait(header); got != want {
			t.Fatalf("rateLimitWait(%q) = %s, want %s", header, got, want)
		}
	}
}

func TestDefaultSourcesUseOneTradePressQuery(t *testing.T) {
	sources, err := DefaultSources()
	if err != nil {
		t.Fatal(err)
	}
	trade := 0
	for _, source := range sources {
		if source.Kind == SourceKindFeed && containsAll(source.URL, "site%3Aglobest.com", "site%3Apei-privaterealestate.com", "site%3Atherealdeal.com") {
			trade++
		}
	}
	if trade != 1 {
		t.Fatalf("found %d combined trade-press queries, want 1", trade)
	}
}

func containsAll(value string, parts ...string) bool {
	for _, part := range parts {
		if !strings.Contains(value, part) {
			return false
		}
	}
	return true
}
