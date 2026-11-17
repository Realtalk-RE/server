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
		{ID: "c", Name: "C"},
	}
	service := NewService(shows, reader, nil, nil)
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
	service := NewService([]Show{{ID: "a", Name: "A", FeedURL: "https://a.example.com/feed"}}, reader, nil, nil)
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
	service := NewService([]Show{{ID: "a", Name: "A", Tone: "blue", Icon: "growth", FeedURL: "https://a/feed"}, {ID: "c", Name: "C"}}, reader, nil, nil)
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

type stubPlaylistSource struct {
	playlists map[string][]string
	videos    map[string]YouTubeVideo
	err       error
	listCalls int
	requested []string
}

func (source *stubPlaylistSource) PlaylistVideoIDs(ctx context.Context, playlistID string) ([]string, error) {
	source.listCalls++
	if source.err != nil {
		return nil, source.err
	}
	return source.playlists[playlistID], nil
}

func (source *stubPlaylistSource) Videos(ctx context.Context, ids []string) ([]YouTubeVideo, error) {
	source.requested = append(source.requested, ids...)
	var videos []YouTubeVideo
	for _, id := range ids {
		if video, ok := source.videos[id]; ok {
			videos = append(videos, video)
		}
	}
	return videos, nil
}

type memoryPlaylistStore struct {
	videos    map[string]YouTubeVideo
	playlists map[string][]string
	syncedAt  map[string]time.Time
}

func newMemoryPlaylistStore() *memoryPlaylistStore {
	return &memoryPlaylistStore{videos: map[string]YouTubeVideo{}, playlists: map[string][]string{}, syncedAt: map[string]time.Time{}}
}

func (store *memoryPlaylistStore) PlaylistSyncedAt(ctx context.Context, playlistID string) (time.Time, error) {
	return store.syncedAt[playlistID], nil
}

func (store *memoryPlaylistStore) SettledVideoIDs(ctx context.Context, ids []string) (map[string]bool, error) {
	settled := map[string]bool{}
	for _, id := range ids {
		if video, ok := store.videos[id]; ok && video.State == BroadcastNone {
			settled[id] = true
		}
	}
	return settled, nil
}

func (store *memoryPlaylistStore) SaveVideos(ctx context.Context, videos []YouTubeVideo, fetchedAt time.Time) error {
	for _, video := range videos {
		store.videos[video.ID] = video
	}
	return nil
}

func (store *memoryPlaylistStore) ReplacePlaylist(ctx context.Context, playlistID string, videoIDs []string, syncedAt time.Time) error {
	var kept []string
	for _, id := range videoIDs {
		if _, ok := store.videos[id]; ok {
			kept = append(kept, id)
		}
	}
	store.playlists[playlistID] = kept
	store.syncedAt[playlistID] = syncedAt
	return nil
}

func (store *memoryPlaylistStore) PlaylistVideos(ctx context.Context, playlistID string, limit int) ([]YouTubeVideo, error) {
	var videos []YouTubeVideo
	for _, id := range store.playlists[playlistID] {
		videos = append(videos, store.videos[id])
	}
	return videos, nil
}

func playlistFixture(day time.Time) *stubPlaylistSource {
	return &stubPlaylistSource{
		playlists: map[string][]string{"PL1": {"long", "clip", "soon"}},
		videos: map[string]YouTubeVideo{
			"long": {ID: "long", Title: " Mortgage Monday ", Description: "Rates explained.\n\nLinks", PublishedAt: day, Duration: 41 * time.Minute, State: BroadcastNone, LargeThumbnailURL: "https://i.ytimg.com/m.jpg"},
			"clip": {ID: "clip", Title: "Clip", PublishedAt: day.Add(time.Hour), Duration: time.Minute, State: BroadcastNone},
			"soon": {ID: "soon", Title: "Soon", PublishedAt: day.Add(2 * time.Hour), State: BroadcastUpcoming},
		},
	}
}

var playlistShow = Show{ID: "mm", Name: "Mortgage Monday", PlaylistID: "PL1"}

func TestPlaylistSyncLooksUpOnlyVideosNotYetStored(t *testing.T) {
	day := time.Date(2026, 11, 10, 12, 0, 0, 0, time.UTC)
	source := playlistFixture(day)
	store := newMemoryPlaylistStore()
	service := NewService([]Show{playlistShow}, nil, source, store)
	now := day
	service.now = func() time.Time { return now }

	_, episodes, err := service.Episodes(context.Background(), "mm", 10)
	if err != nil || len(episodes) != 1 {
		t.Fatalf("episodes = %+v err = %v, want only the full-length upload", episodes, err)
	}
	got := episodes[0]
	if got.ID != "long" || got.ShowID != "mm" || got.Title != "Mortgage Monday" || got.Summary != "Rates explained." ||
		got.Link != "https://www.youtube.com/watch?v=long" || got.Thumbnail != "https://i.ytimg.com/m.jpg" {
		t.Fatalf("episode = %+v", got)
	}
	if strings.Join(source.requested, ",") != "long,clip,soon" {
		t.Fatalf("first sync looked up %v", source.requested)
	}

	source.requested = nil
	source.playlists["PL1"] = []string{"new", "long", "clip", "soon"}
	source.videos["new"] = YouTubeVideo{ID: "new", Title: "New", PublishedAt: day.Add(3 * time.Hour), Duration: 30 * time.Minute, State: BroadcastNone}
	now = now.Add(feedTTL + time.Minute)

	_, episodes, _ = service.Episodes(context.Background(), "mm", 10)
	if strings.Join(source.requested, ",") != "new,soon" {
		t.Fatalf("second sync looked up %v, want only the new video and the scheduled stream", source.requested)
	}
	if len(episodes) != 2 || episodes[0].ID != "new" {
		t.Fatalf("episodes = %+v, want new then long", episodes)
	}
}

func TestPlaylistShowAnswersFromTheDatabaseAfterARestart(t *testing.T) {
	day := time.Date(2026, 11, 10, 12, 0, 0, 0, time.UTC)
	store := newMemoryPlaylistStore()
	first := NewService([]Show{playlistShow}, nil, playlistFixture(day), store)
	first.now = func() time.Time { return day }
	first.Latest(context.Background())

	source := playlistFixture(day)
	restarted := NewService([]Show{playlistShow}, nil, source, store)
	restarted.now = func() time.Time { return day.Add(10 * time.Minute) }
	latest := restarted.Latest(context.Background())
	if latest == nil || latest.ID != "long" {
		t.Fatalf("latest = %+v, want long", latest)
	}
	if source.listCalls != 0 || len(source.requested) != 0 {
		t.Fatalf("restart called YouTube %d times for %v, want none", source.listCalls, source.requested)
	}
}

func TestPlaylistShowKeepsStoredEpisodesWhenYouTubeFails(t *testing.T) {
	day := time.Date(2026, 11, 10, 12, 0, 0, 0, time.UTC)
	source := playlistFixture(day)
	store := newMemoryPlaylistStore()
	service := NewService([]Show{playlistShow}, nil, source, store)
	now := day
	service.now = func() time.Time { return now }
	service.Latest(context.Background())

	restarted := NewService([]Show{playlistShow}, nil, &stubPlaylistSource{err: errors.New("quota exceeded")}, store)
	restarted.now = func() time.Time { return now.Add(feedTTL + time.Minute) }
	if latest := restarted.Latest(context.Background()); latest == nil || latest.ID != "long" {
		t.Fatalf("latest = %+v, want the stored episode", latest)
	}
}

func TestPlaylistShowWithoutAnAPIKeyServesStoredEpisodes(t *testing.T) {
	day := time.Date(2026, 11, 10, 12, 0, 0, 0, time.UTC)
	store := newMemoryPlaylistStore()
	seeded := NewService([]Show{playlistShow}, nil, playlistFixture(day), store)
	seeded.now = func() time.Time { return day }
	seeded.Latest(context.Background())

	service := NewService([]Show{playlistShow}, nil, &stubPlaylistSource{err: ErrYouTubeDisabled}, store)
	service.now = func() time.Time { return day.Add(2 * feedTTL) }
	if latest := service.Latest(context.Background()); latest == nil || latest.ID != "long" {
		t.Fatalf("latest = %+v, want the stored episode", latest)
	}
}
