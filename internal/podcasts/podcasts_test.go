package podcasts

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

const sampleFeed = `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
<channel>
  <title>The Rent Report</title>
  <item>
    <title>Phoenix rents vs prices</title>
    <guid>ep-2</guid>
    <link>https://podcasts.example.com/ep-2</link>
    <pubDate>Tue, 10 Nov 2026 12:00:00 +0000</pubDate>
    <description>&lt;p&gt;Why Phoenix rents keep &lt;b&gt;rising&lt;/b&gt; while prices fall.&lt;/p&gt;</description>
    <itunes:duration>38:12</itunes:duration>
    <enclosure url="https://cdn.example.com/ep-2.mp3" type="audio/mpeg" length="1"/>
  </item>
  <item>
    <title>Older</title>
    <guid>ep-1</guid>
    <pubDate>Mon, 02 Nov 2026 12:00:00 +0000</pubDate>
    <itunes:summary>Plain summary.</itunes:summary>
    <itunes:duration>2292</itunes:duration>
    <enclosure url="https://cdn.example.com/ep-1.mp3" type="audio/mpeg" length="1"/>
  </item>
  <item>
    <title>No audio</title>
    <enclosure url="http://insecure.example.com/x.mp3" type="audio/mpeg"/>
  </item>
</channel>
</rss>`

func TestParseRSS(t *testing.T) {
	episodes, err := parseRSS([]byte(sampleFeed), "rent-report")
	if err != nil {
		t.Fatal(err)
	}
	if len(episodes) != 2 {
		t.Fatalf("episodes = %d, want 2 (insecure audio skipped)", len(episodes))
	}
	first := episodes[0]
	if first.ID != "ep-2" || first.Summary != "Why Phoenix rents keep rising while prices fall." ||
		first.Duration != 38*time.Minute+12*time.Second || first.AudioURL != "https://cdn.example.com/ep-2.mp3" ||
		first.PublishedAt.IsZero() || first.Link == "" {
		t.Fatalf("first = %+v", first)
	}
	if episodes[1].Summary != "Plain summary." || episodes[1].Duration != 2292*time.Second {
		t.Fatalf("second = %+v", episodes[1])
	}
}

func TestParseItunesDuration(t *testing.T) {
	cases := map[string]time.Duration{
		"2292": 2292 * time.Second, "38:12": 38*time.Minute + 12*time.Second,
		"1:02:05": time.Hour + 2*time.Minute + 5*time.Second, "": 0, "abc": 0, "1:2:3:4": 0,
	}
	for value, want := range cases {
		if got := parseItunesDuration(value); got != want {
			t.Errorf("parseItunesDuration(%q) = %v, want %v", value, got, want)
		}
	}
}

func TestPlainTextCutsOnAWord(t *testing.T) {
	got := plainText(strings.Repeat("word ", 100), 30)
	if !strings.HasSuffix(got, "…") || len([]rune(got)) > 31 || strings.Contains(got, "wor…") {
		t.Fatalf("plainText = %q", got)
	}
}

func TestDefaultShowsParse(t *testing.T) {
	shows, err := DefaultShows()
	if err != nil {
		t.Fatal(err)
	}
	if len(shows) == 0 {
		t.Fatal("no shows")
	}
}

type stubReader struct {
	episodes map[string][]Episode
	err      error
	calls    int
}

func (reader *stubReader) Episodes(ctx context.Context, show Show) ([]Episode, error) {
	reader.calls++
	return reader.episodes[show.ID], reader.err
}

func TestServiceCachesAndPicksNewest(t *testing.T) {
	day := time.Date(2026, 11, 1, 0, 0, 0, 0, time.UTC)
	reader := &stubReader{episodes: map[string][]Episode{
		"a": {{ID: "a1", PublishedAt: day}, {ID: "a2", PublishedAt: day.AddDate(0, 0, 5)}},
		"b": {{ID: "b1", PublishedAt: day.AddDate(0, 0, 3)}},
	}}
	shows := []Show{
		{ID: "a", Name: "A", FeedURL: "https://a.example.com/feed"},
		{ID: "b", Name: "B", FeedURL: "https://b.example.com/feed"},
		{ID: "c", Name: "C"}, // no feed yet
	}
	service := NewService(shows, reader)
	now := day
	service.now = func() time.Time { return now }

	if latest := service.Latest(context.Background()); latest == nil || latest.ID != "a2" {
		t.Fatalf("latest = %+v, want a2", latest)
	}
	_, episodes, err := service.Episodes(context.Background(), "a", 10)
	if err != nil || episodes[0].ID != "a2" {
		t.Fatalf("episodes = %+v err = %v (want newest first)", episodes, err)
	}
	if reader.calls != 2 {
		t.Fatalf("calls = %d, want 2 (cached, show c never fetched)", reader.calls)
	}
	if _, _, err := service.Episodes(context.Background(), "nope", 1); !errors.Is(err, ErrUnknownShow) {
		t.Fatalf("err = %v", err)
	}
	now = now.Add(feedTTL + time.Minute)
	service.Latest(context.Background())
	if reader.calls != 4 {
		t.Fatalf("calls = %d, want 4 after TTL", reader.calls)
	}
}

func TestServiceKeepsLastGoodCopyOnFailure(t *testing.T) {
	reader := &stubReader{episodes: map[string][]Episode{"a": {{ID: "a1"}}}}
	service := NewService([]Show{{ID: "a", Name: "A", FeedURL: "https://a.example.com/feed"}}, reader)
	now := time.Date(2026, 11, 1, 0, 0, 0, 0, time.UTC)
	service.now = func() time.Time { return now }
	service.Latest(context.Background())

	reader.err = errors.New("host down")
	now = now.Add(feedTTL + time.Minute)
	if latest := service.Latest(context.Background()); latest == nil || latest.ID != "a1" {
		t.Fatalf("latest = %+v, want last good copy", latest)
	}
}

func TestListEndpoint(t *testing.T) {
	reader := &stubReader{episodes: map[string][]Episode{
		"a": {{ID: "a1", Title: "Ep", PublishedAt: time.Date(2026, 11, 10, 0, 0, 0, 0, time.UTC), Duration: 38*time.Minute + 12*time.Second, AudioURL: "https://cdn/x.mp3"}},
	}}
	service := NewService([]Show{{ID: "a", Name: "A", Tone: "blue", Icon: "growth", FeedURL: "https://a/feed"}, {ID: "c", Name: "C"}}, reader)
	handler := NewHTTPHandler(service)

	response := httptest.NewRecorder()
	handler.List(response, httptest.NewRequest(http.MethodGet, "/api/v1/podcasts", nil))
	var body struct {
		Shows  []showView   `json:"shows"`
		Latest *episodeView `json:"latest"`
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if len(body.Shows) != 2 || body.Shows[1].Latest != nil || body.Latest == nil || body.Latest.Length != "38:12" ||
		body.Latest.Show != "A" || body.Latest.Tone != "blue" {
		t.Fatalf("body = %+v latest = %+v", body.Shows, body.Latest)
	}
}
