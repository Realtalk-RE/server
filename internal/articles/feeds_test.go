package articles

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

const sampleRSS = `<?xml version="1.0"?>
<rss version="2.0">
  <channel>
    <title>Example Investor News</title>
    <item>
      <title>Airbnb changes host rules</title>
      <link>https://example.test/airbnb-rules</link>
      <description>Airbnb announced new restrictions for hosts.</description>
      <pubDate>Tue, 11 Nov 2026 10:00:00 +0000</pubDate>
    </item>
    <item>
      <title>Rates tick down</title>
      <link>https://example.test/rates</link>
      <description>Mortgage rates fell this week.</description>
      <pubDate>Tue, 11 Nov 2026 08:00:00 +0000</pubDate>
    </item>
  </channel>
</rss>`

const sampleAtom = `<?xml version="1.0"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Example Atom Feed</title>
  <entry>
    <title>New zoning rule proposed</title>
    <link rel="alternate" href="https://example.test/zoning"/>
    <summary>A city council proposed a new zoning rule.</summary>
    <updated>2026-11-11T10:00:00Z</updated>
  </entry>
</feed>`

func TestFetchItemsParsesRSS(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/rss+xml")
		_, _ = w.Write([]byte(sampleRSS))
	}))
	defer server.Close()

	fetcher := NewRSSAtomFetcher()
	items, err := fetcher.FetchItems(context.Background(), server.URL)
	if err != nil {
		t.Fatal(err)
	}
	if len(items) != 2 {
		t.Fatalf("expected 2 items, got %d", len(items))
	}
	if items[0].SourceURL != "https://example.test/airbnb-rules" {
		t.Fatalf("unexpected source url: %q", items[0].SourceURL)
	}
	if items[0].SourceOutlet != "Example Investor News" {
		t.Fatalf("unexpected outlet: %q", items[0].SourceOutlet)
	}
	if items[0].PublishedAt.IsZero() {
		t.Fatal("expected a parsed published date")
	}
}

func TestFetchItemsParsesAtom(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/atom+xml")
		_, _ = w.Write([]byte(sampleAtom))
	}))
	defer server.Close()

	fetcher := NewRSSAtomFetcher()
	items, err := fetcher.FetchItems(context.Background(), server.URL)
	if err != nil {
		t.Fatal(err)
	}
	if len(items) != 1 {
		t.Fatalf("expected 1 item, got %d", len(items))
	}
	if items[0].SourceURL != "https://example.test/zoning" {
		t.Fatalf("unexpected source url: %q", items[0].SourceURL)
	}
	if items[0].SourceOutlet != "Example Atom Feed" {
		t.Fatalf("unexpected outlet: %q", items[0].SourceOutlet)
	}
}

func TestFetchItemsRejectsUnrecognizedFeed(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(`<html><body>not a feed</body></html>`))
	}))
	defer server.Close()

	fetcher := NewRSSAtomFetcher()
	if _, err := fetcher.FetchItems(context.Background(), server.URL); err == nil {
		t.Fatal("expected an error for an unrecognized feed")
	}
}

func TestFetchItemsReturnsErrorOnFailureStatus(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusNotFound)
	}))
	defer server.Close()

	fetcher := NewRSSAtomFetcher()
	if _, err := fetcher.FetchItems(context.Background(), server.URL); err == nil {
		t.Fatal("expected an error for a non-2xx response")
	}
}

func TestOutletFromURL(t *testing.T) {
	tests := []struct {
		url  string
		want string
	}{
		{url: "https://www.example.test/feed.xml", want: "example.test"},
		{url: "https://news.example.test/feed.xml", want: "news.example.test"},
		{url: "not a url", want: "source"},
	}
	for _, test := range tests {
		if got := outletFromURL(test.url); got != test.want {
			t.Errorf("outletFromURL(%q) = %q, want %q", test.url, got, test.want)
		}
	}
}

func TestParseFeedTimeFallsBackToNowOnUnparseable(t *testing.T) {
	before := time.Now().Add(-time.Second)
	got := parseFeedTime("not a date")
	if got.Before(before) {
		t.Fatalf("expected a fallback near now, got %v", got)
	}
}
