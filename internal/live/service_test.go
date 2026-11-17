package live

import (
	"context"
	"encoding/xml"
	"errors"
	"strings"
	"testing"
	"time"
)

type stubSource struct {
	videos  []Video
	err     error
	calls   int
	lookups []string
}

const stubUploadsPlaylist = "UUchannel"

func (source *stubSource) RecentUploads(context.Context) (ChannelUploads, error) {
	source.calls++
	if source.err != nil {
		return ChannelUploads{}, source.err
	}
	feed := make([]FeedVideo, 0, len(source.videos))
	for _, video := range source.videos {
		feed = append(feed, FeedVideo{ID: video.ID, Short: video.Short})
	}
	return ChannelUploads{PlaylistID: stubUploadsPlaylist, Videos: feed}, nil
}

func (source *stubSource) Videos(ctx context.Context, ids []string) ([]Video, error) {
	source.lookups = append(source.lookups, ids...)
	wanted := map[string]bool{}
	for _, id := range ids {
		wanted[id] = true
	}
	var videos []Video
	for _, video := range source.videos {
		if wanted[video.ID] {
			videos = append(videos, video)
		}
	}
	return videos, nil
}

type memoryChannelStore struct {
	videos map[string]map[string]Video
}

func newMemoryChannelStore() *memoryChannelStore {
	return &memoryChannelStore{videos: map[string]map[string]Video{}}
}

func (store *memoryChannelStore) StoredChannelVideoIDs(ctx context.Context, playlistID string, ids []string) (map[string]bool, error) {
	stored := map[string]bool{}
	for _, id := range ids {
		if _, ok := store.videos[playlistID][id]; ok {
			stored[id] = true
		}
	}
	return stored, nil
}

func (store *memoryChannelStore) SaveChannelVideos(ctx context.Context, playlistID string, videos []Video, fetchedAt time.Time) error {
	if store.videos[playlistID] == nil {
		store.videos[playlistID] = map[string]Video{}
	}
	for _, video := range videos {
		store.videos[playlistID][video.ID] = video
	}
	return nil
}

func (store *memoryChannelStore) ChannelVideos(ctx context.Context, playlistID string, limit int) ([]Video, error) {
	var videos []Video
	for _, video := range store.videos[playlistID] {
		videos = append(videos, video)
	}
	return videos, nil
}

func newTestService(source *stubSource) *LiveService {
	return NewLiveService(source, newMemoryChannelStore())
}

func TestLiveStatusPicksOnlyAStreamOnAirNow(t *testing.T) {
	started := time.Date(2026, 11, 12, 17, 0, 0, 0, time.UTC)
	tests := []struct {
		name   string
		videos []Video
		want   Status
	}{
		{name: "no videos", want: Status{}},
		{name: "ordinary upload", videos: []Video{{ID: "a", State: BroadcastNone}}, want: Status{}},
		{name: "scheduled stream", videos: []Video{{ID: "a", State: BroadcastUpcoming}}, want: Status{}},
		{
			name:   "ended stream",
			videos: []Video{{ID: "a", State: BroadcastLive, StartedAt: started, EndedAt: started.Add(time.Hour)}},
			want:   Status{},
		},
		{
			name: "live stream after an upload",
			videos: []Video{
				{ID: "a", State: BroadcastNone, Title: "Old"},
				{ID: "b", State: BroadcastLive, StartedAt: started, Title: "On air", Channel: "RealTalk", Viewers: 184},
			},
			want: Status{Live: true, Title: "On air", Channel: "RealTalk", URL: "https://www.youtube.com/watch?v=b", Viewers: 184},
		},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			if got := liveStatus(test.videos); got != test.want {
				t.Fatalf("liveStatus() = %+v, want %+v", got, test.want)
			}
		})
	}
}

func TestStatusChecksYouTubeAtMostOncePerTTL(t *testing.T) {
	now := time.Date(2026, 11, 12, 17, 0, 0, 0, time.UTC)
	source := &stubSource{videos: []Video{{ID: "b", State: BroadcastLive, StartedAt: now}}}
	service := newTestService(source)
	service.now = func() time.Time { return now }

	if !service.Status(context.Background()).Live {
		t.Fatal("expected live")
	}
	service.Status(context.Background())
	if source.calls != 1 {
		t.Fatalf("calls = %d within the TTL, want 1", source.calls)
	}

	now = now.Add(statusTTL)
	source.videos = nil
	if service.Status(context.Background()).Live {
		t.Fatal("expected not live after the stream ended")
	}
	if source.calls != 2 {
		t.Fatalf("calls = %d after the TTL, want 2", source.calls)
	}
}

func TestStatusKeepsLastKnownOnError(t *testing.T) {
	now := time.Date(2026, 11, 12, 17, 0, 0, 0, time.UTC)
	source := &stubSource{videos: []Video{{ID: "b", State: BroadcastLive, StartedAt: now}}}
	service := newTestService(source)
	service.now = func() time.Time { return now }
	service.Status(context.Background())

	now = now.Add(statusTTL)
	source.err = errors.New("youtube down")
	if !service.Status(context.Background()).Live {
		t.Fatal("expected the last known status on error")
	}
}

func TestUnconfiguredSourceReportsNotLive(t *testing.T) {
	uploads, err := NewYouTubeVideoSource(Config{}).RecentUploads(context.Background())
	if err != nil || uploads.PlaylistID != "" || uploads.Videos != nil {
		t.Fatalf("RecentUploads() = %+v, %v; want nothing", uploads, err)
	}
}

func TestIsChannelIDTellsIDsFromHandles(t *testing.T) {
	for value, want := range map[string]bool{
		"UCIjA0OsOnhxNI520ENsW8Yw": true,
		"davidgreene24":            false,
		"@davidgreene24":           false,
		"UCshort":                  false,
	} {
		if got := isChannelID(value); got != want {
			t.Errorf("isChannelID(%q) = %v, want %v", value, got, want)
		}
	}
}

func TestParseISODuration(t *testing.T) {
	tests := map[string]time.Duration{
		"PT12M48S": 12*time.Minute + 48*time.Second,
		"PT1H2M5S": time.Hour + 2*time.Minute + 5*time.Second,
		"PT45S":    45 * time.Second,
		"P1DT2H":   26 * time.Hour,
		"P0D":      0,
		"":         0,
		"12:48":    0,
	}
	for value, want := range tests {
		if got := parseISODuration(value); got != want {
			t.Errorf("parseISODuration(%q) = %v, want %v", value, got, want)
		}
	}
}

func TestFormatDuration(t *testing.T) {
	tests := map[time.Duration]string{
		0:                               "",
		12*time.Minute + 48*time.Second: "12:48",
		time.Hour + 2*time.Minute + 5*time.Second: "1:02:05",
		9 * time.Second: "0:09",
	}
	for duration, want := range tests {
		if got := formatDuration(duration); got != want {
			t.Errorf("formatDuration(%v) = %q, want %q", duration, got, want)
		}
	}
}

func TestVideosListsOnlyFinishedVideosNewestFirst(t *testing.T) {
	now := time.Date(2026, 11, 12, 17, 0, 0, 0, time.UTC)
	source := &stubSource{videos: []Video{
		{ID: "old", State: BroadcastNone, PublishedAt: now.Add(-48 * time.Hour), Duration: 8 * time.Minute},
		{ID: "onair", State: BroadcastLive, StartedAt: now, PublishedAt: now},
		{ID: "soon", State: BroadcastUpcoming, PublishedAt: now.Add(time.Hour)},
		{ID: "past-stream", State: BroadcastLive, StartedAt: now.Add(-3 * time.Hour), EndedAt: now.Add(-2 * time.Hour), PublishedAt: now.Add(-3 * time.Hour)},
		{ID: "new", State: BroadcastNone, PublishedAt: now.Add(-time.Hour), Duration: 12*time.Minute + 48*time.Second, Title: "Mesa 3/2", ThumbnailURL: "https://i.ytimg.com/x.jpg"},
	}}
	service := newTestService(source)
	service.now = func() time.Time { return now }

	items := service.Videos(context.Background(), 10)
	var ids []string
	for _, item := range items {
		ids = append(ids, item.ID)
	}
	if want := "new,past-stream,old"; strings.Join(ids, ",") != want {
		t.Fatalf("ids = %v, want %s", ids, want)
	}
	first := items[0]
	if first.Duration != "12:48" || first.URL != "https://www.youtube.com/watch?v=new" || first.PublishedAt == "" || first.Thumbnail == "" {
		t.Fatalf("first = %+v", first)
	}
	if got := service.Videos(context.Background(), 1); len(got) != 1 {
		t.Fatalf("limit 1 gave %d", len(got))
	}
	service.Status(context.Background())
	if source.calls != 1 {
		t.Fatalf("calls = %d, want 1", source.calls)
	}
}

func TestVideosLeavesOutShorts(t *testing.T) {
	now := time.Date(2026, 11, 16, 17, 0, 0, 0, time.UTC)
	source := &stubSource{videos: []Video{
		{ID: "short", State: BroadcastNone, PublishedAt: now, Duration: 40 * time.Second, Short: true},
		{ID: "long", State: BroadcastNone, PublishedAt: now.Add(-time.Hour), Duration: 22 * time.Minute},
	}}
	service := newTestService(source)
	service.now = func() time.Time { return now }

	items := service.Videos(context.Background(), 10)
	if len(items) != 1 || items[0].ID != "long" {
		t.Fatalf("items = %+v, want only long", items)
	}
}

func TestMergeFeedEntriesMarksShortsAndDropsDuplicates(t *testing.T) {
	const feed = `<feed xmlns="http://www.w3.org/2005/Atom" xmlns:yt="http://www.youtube.com/xml/schemas/2015">
<entry><yt:videoId>s1</yt:videoId><link rel="alternate" href="https://www.youtube.com/shorts/s1"/></entry>
<entry><yt:videoId>l1</yt:videoId><link rel="alternate" href="https://www.youtube.com/watch?v=l1"/></entry>
</feed>`
	var uploads uploadsFeed
	if err := xml.Unmarshal([]byte(feed), &uploads); err != nil {
		t.Fatal(err)
	}
	longForm := []feedEntry{{VideoID: "l1"}, {VideoID: "l2"}}

	ids, shorts := mergeFeedEntries(uploads.Entries, longForm)
	if got := strings.Join(ids, ","); got != "s1,l1,l2" {
		t.Fatalf("ids = %s", got)
	}
	if !shorts["s1"] || shorts["l1"] || shorts["l2"] {
		t.Fatalf("shorts = %v", shorts)
	}
}

func TestLongFormPlaylistIDSwapsTheChannelPrefix(t *testing.T) {
	if got := longFormPlaylistID("UCIjA0OsOnhxNI520ENsW8Yw"); got != "UULFIjA0OsOnhxNI520ENsW8Yw" {
		t.Fatalf("got %s", got)
	}
}

func TestVideosLeavesOutClipsUnderThreeMinutes(t *testing.T) {
	now := time.Date(2026, 11, 16, 17, 0, 0, 0, time.UTC)
	source := &stubSource{videos: []Video{
		{ID: "clip", State: BroadcastNone, PublishedAt: now, Duration: 65 * time.Second},
		{ID: "edge", State: BroadcastNone, PublishedAt: now.Add(-time.Minute), Duration: 3 * time.Minute},
		{ID: "unknown", State: BroadcastNone, PublishedAt: now.Add(-2 * time.Minute)},
	}}
	service := newTestService(source)
	service.now = func() time.Time { return now }

	var ids []string
	for _, item := range service.Videos(context.Background(), 10) {
		ids = append(ids, item.ID)
	}
	if got := strings.Join(ids, ","); got != "edge,unknown" {
		t.Fatalf("ids = %s, want edge,unknown", got)
	}
}

func TestRefreshLooksUpOnlyVideosNotYetStored(t *testing.T) {
	now := time.Date(2026, 11, 16, 17, 0, 0, 0, time.UTC)
	source := &stubSource{videos: []Video{
		{ID: "done", State: BroadcastNone, PublishedAt: now.Add(-time.Hour), Duration: 20 * time.Minute},
		{ID: "soon", State: BroadcastUpcoming, PublishedAt: now.Add(time.Hour)},
	}}
	service := newTestService(source)
	service.now = func() time.Time { return now }
	service.Status(context.Background())

	source.lookups = nil
	now = now.Add(statusTTL)
	items := service.Videos(context.Background(), 10)
	if got := strings.Join(source.lookups, ","); got != "soon" {
		t.Fatalf("second check looked up %q, want only the scheduled stream", got)
	}
	if len(items) != 1 || items[0].ID != "done" {
		t.Fatalf("items = %+v, want the stored upload", items)
	}
}

func TestRefreshWithEverythingStoredSpendsNoQuota(t *testing.T) {
	now := time.Date(2026, 11, 16, 17, 0, 0, 0, time.UTC)
	source := &stubSource{videos: []Video{{ID: "done", State: BroadcastNone, PublishedAt: now, Duration: 20 * time.Minute}}}
	store := newMemoryChannelStore()
	first := NewLiveService(source, store)
	first.now = func() time.Time { return now }
	first.Status(context.Background())

	source.lookups = nil
	restarted := NewLiveService(source, store)
	restarted.now = func() time.Time { return now }
	items := restarted.Videos(context.Background(), 10)
	if len(source.lookups) != 0 {
		t.Fatalf("restart looked up %v, want nothing", source.lookups)
	}
	if len(items) != 1 || items[0].ID != "done" {
		t.Fatalf("items = %+v", items)
	}
	if restarted.Status(context.Background()).Live {
		t.Fatal("a stored upload is never live")
	}
}

func TestUploadsPlaylistIDSwapsTheChannelPrefix(t *testing.T) {
	if got := uploadsPlaylistID("UCIjA0OsOnhxNI520ENsW8Yw"); got != "UUIjA0OsOnhxNI520ENsW8Yw" {
		t.Fatalf("got %s", got)
	}
}
