package articles

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

func TestCanonicalURL(t *testing.T) {
	cases := map[string]string{
		"https://www.Example.com/a/story/?utm_source=x&utm_medium=y#top": "https://example.com/a/story",
		"http://example.com/story?id=7&fbclid=abc":                       "https://example.com/story?id=7",
		"https://example.com/":                                           "https://example.com/",
		"not a url":                                                      "not a url",
	}
	for in, want := range cases {
		if got := CanonicalURL(in); got != want {
			t.Errorf("CanonicalURL(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestMentionsRealEstateMatchesWholeWords(t *testing.T) {
	yes := []string{
		"Phoenix rents rise for a fourth month",
		"Mortgage rates fall to 6.5%",
		"Blackstone buys 3,000 apartments in Texas",
		"Foreclosures climb in Florida",
		"Office market vacancy hits a record",
	}
	no := []string{
		"Current events: the parent company reports earnings",
		"Taylor Swift announces a new tour",
		"Software developer acquisition closes",
	}
	for _, title := range yes {
		if !mentionsRealEstate(FeedItem{Title: title}) {
			t.Errorf("expected %q to be about real estate", title)
		}
	}
	for _, title := range no {
		if mentionsRealEstate(FeedItem{Title: title}) {
			t.Errorf("expected %q not to be about real estate", title)
		}
	}
}

func TestIsBlocked(t *testing.T) {
	if !isBlocked(FeedItem{Title: "Sponsored: the best mortgage app in town"}) {
		t.Error("expected a sponsored item to be blocked")
	}
	if !isBlocked(FeedItem{Title: "Inside the celebrity mansion market"}) {
		t.Error("expected celebrity gossip to be blocked")
	}
	for _, title := range []string{
		"Inside Bill Belichick's Estimated $15 Million Nantucket Real Estate Empire",
		"Where Does Joe Burrow Live? Unpacking His Real Estate Portfolio",
		"Form 10-Q Starwood Real Estate For: Sep 30",
		"REAL ESTATE",
	} {
		if !isBlocked(FeedItem{Title: title}) {
			t.Errorf("expected %q to be blocked", title)
		}
	}
	if isBlocked(FeedItem{Title: "Austin insurance quotes jump at renewal"}) {
		t.Error("expected a news item not to be blocked")
	}
}

func TestSameStory(t *testing.T) {
	a := titleWords("Fed holds interest rates steady as mortgage costs ease")
	b := titleWords("Fed holds interest rates steady; mortgage costs ease slightly")
	c := titleWords("Phoenix apartment rents climb for fourth straight month")
	if !sameStory(a, b) {
		t.Error("expected two reports of the same Fed story to match")
	}
	if sameStory(a, c) {
		t.Error("expected unrelated stories not to match")
	}
	if sameStory(titleWords("Rates fall"), titleWords("Rates fall")) {
		t.Error("expected very short headlines never to match")
	}
}

func TestIngestFiltersAndDedupes(t *testing.T) {
	now := time.Date(2026, 11, 12, 12, 0, 0, 0, time.UTC)
	fetcher := &fakeFetcher{itemsByFeed: map[string][]FeedItem{
		"https://broad.test": {
			{SourceURL: "https://a.test/fed?utm_source=x", Title: "Fed holds interest rates steady as mortgage costs ease", PublishedAt: now.Add(-time.Hour)},
			{SourceURL: "https://b.test/pop", Title: "Pop star announces world tour dates", PublishedAt: now.Add(-time.Hour)},
			{SourceURL: "https://c.test/ad", Title: "Sponsored: refinance your mortgage today", PublishedAt: now.Add(-time.Hour)},
			{SourceURL: "https://d.test/old", Title: "Home prices rise in Ohio", PublishedAt: now.Add(-10 * 24 * time.Hour)},
		},
		"https://trade.test": {
			{SourceURL: "https://e.test/fed", Title: "Fed holds interest rates steady; mortgage costs ease slightly", PublishedAt: now.Add(-2 * time.Hour)},
			{SourceURL: "https://f.test/deal", Title: "Prado Group acquires another batch of Veritas units", PublishedAt: now.Add(-3 * time.Hour)},
		},
	}}
	store := &fakeStore{existing: map[string]bool{}}
	service := NewArticleService(fetcher, &fakeRewriter{}, store)
	service.now = func() time.Time { return now }

	stats := service.Ingest(context.Background(), []Source{
		{Name: "broad", Kind: SourceKindFeed, URL: "https://broad.test", Broad: true},
		{Name: "trade", Kind: SourceKindFeed, URL: "https://trade.test"},
	})

	if len(store.inserted) != 2 {
		t.Fatalf("expected 2 inserts (Fed story once + the trade deal), got %d: %+v", len(store.inserted), stats)
	}
	if store.inserted[0].SourceURL != "https://a.test/fed" {
		t.Errorf("expected the newest Fed report with a clean link first, got %q", store.inserted[0].SourceURL)
	}
	if stats.OffTopic != 1 || stats.Blocked != 1 || stats.TooOld != 1 || stats.Duplicate != 1 {
		t.Errorf("unexpected stats: %+v", stats)
	}
}

func TestIngestStopsAtMaxPerRun(t *testing.T) {
	fetcher := &fakeFetcher{itemsByFeed: map[string][]FeedItem{
		"https://feed.test/a": {
			{SourceURL: "https://x.test/1", Title: "First story about Austin rents"},
			{SourceURL: "https://x.test/2", Title: "Second story on Ohio foreclosures"},
			{SourceURL: "https://x.test/3", Title: "Third story covering Miami condos"},
		},
	}}
	store := &fakeStore{existing: map[string]bool{}}
	service := NewArticleService(fetcher, &fakeRewriter{}, store)
	service.MaxPerRun = 2
	service.Ingest(context.Background(), FeedSources("https://feed.test/a"))
	if len(store.inserted) != 2 {
		t.Fatalf("expected the run to stop at 2, got %d", len(store.inserted))
	}
}

func TestDefaultSourcesParse(t *testing.T) {
	sources, err := DefaultSources()
	if err != nil {
		t.Fatal(err)
	}
	if len(sources) == 0 {
		t.Fatal("expected at least one default source")
	}
}

func TestFetchItemsUsesGoogleNewsSourceTag(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("User-Agent") != userAgent {
			t.Errorf("expected the worker's user agent, got %q", r.Header.Get("User-Agent"))
		}
		_, _ = w.Write([]byte(`<?xml version="1.0"?><rss version="2.0"><channel><title>"real estate" - Google News</title>
<item><title>Office distress spreads to the Sun Belt - GlobeSt</title><link>https://news.google.com/rss/articles/abc</link>
<description>&lt;a href="https://news.google.com/rss/articles/abc"&gt;Office distress&lt;/a&gt;</description>
<pubDate>Wed, 12 Nov 2026 14:00:00 GMT</pubDate><source url="https://www.globest.com">GlobeSt</source></item>
</channel></rss>`))
	}))
	defer server.Close()

	items, err := NewRSSAtomFetcher().FetchItems(context.Background(), server.URL)
	if err != nil {
		t.Fatal(err)
	}
	if len(items) != 1 {
		t.Fatalf("expected 1 item, got %d", len(items))
	}
	if items[0].SourceOutlet != "GlobeSt" || items[0].Title != "Office distress spreads to the Sun Belt" || items[0].Summary != "" {
		t.Fatalf("unexpected item: %+v", items[0])
	}
}

func TestXListFetcherKeepsPostsThatLinkToArticles(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/lists/85371037/tweets" {
			t.Errorf("unexpected path %q", r.URL.Path)
		}
		if r.Header.Get("Authorization") != "Bearer tok" {
			t.Errorf("missing bearer token")
		}
		_, _ = w.Write([]byte(`{"data":[
{"id":"1","text":"Rents are up again https://t.co/a","created_at":"2026-11-12T10:00:00Z",
 "entities":{"urls":[{"expanded_url":"https://www.wsj.com/rents","title":"Rents rise again","description":"A fourth month."}]}},
{"id":"2","text":"Just an opinion, no link","created_at":"2026-11-12T10:00:00Z","entities":{}},
{"id":"3","text":"Quote post https://t.co/b","created_at":"2026-11-12T10:00:00Z",
 "entities":{"urls":[{"expanded_url":"https://x.com/someone/status/9"}]}}
]}`))
	}))
	defer server.Close()

	fetcher := NewXListFetcher("tok")
	fetcher.baseURL = server.URL
	items, err := fetcher.FetchItems(context.Background(), "85371037")
	if err != nil {
		t.Fatal(err)
	}
	if len(items) != 1 {
		t.Fatalf("expected only the post with an article link, got %d", len(items))
	}
	if items[0].SourceURL != "https://www.wsj.com/rents" || items[0].Title != "Rents rise again" || items[0].SourceOutlet != "wsj.com" {
		t.Fatalf("unexpected item: %+v", items[0])
	}
}

func TestIngestStopsAfterRepeatedFailures(t *testing.T) {
	var items []FeedItem
	urls := map[string]error{}
	for i, title := range []string{"Austin rents fall again", "Ohio foreclosures rise sharply", "Miami condo prices slip", "Phoenix landlords cut rents", "Denver home sales stall out"} {
		u := "https://x.test/" + string(rune('a'+i))
		items = append(items, FeedItem{SourceURL: u, Title: title})
		urls[u] = errors.New("bad key")
	}
	fetcher := &fakeFetcher{itemsByFeed: map[string][]FeedItem{"https://feed.test/a": items}}
	service := NewArticleService(fetcher, &fakeRewriter{errBySourceURL: urls}, &fakeStore{existing: map[string]bool{}})
	stats := service.Ingest(context.Background(), FeedSources("https://feed.test/a"))
	if stats.Failed != maxFailuresInARow {
		t.Fatalf("expected the run to stop after %d failures, got %d", maxFailuresInARow, stats.Failed)
	}
}
