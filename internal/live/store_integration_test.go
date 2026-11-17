package live

import (
	"context"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
)

func integrationPool(t *testing.T) (*pgxpool.Pool, context.Context) {
	t.Helper()
	databaseURL := os.Getenv("TEST_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("set TEST_DATABASE_URL through go run ./cmd/dev test")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	t.Cleanup(cancel)
	pool, err := pgxpool.New(ctx, databaseURL)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	return pool, ctx
}

func uniqueID(prefix string) string {
	return prefix + "_" + strings.ReplaceAll(uuid.NewString()[:8], "-", "")
}

func TestLiveStoreKeepsFinishedLongFormVideos(t *testing.T) {
	pool, ctx := integrationPool(t)
	store := NewPostgresLiveStore(pool)
	playlistID := uniqueID("UU")
	now := time.Date(2026, 11, 16, 17, 0, 0, 0, time.UTC)
	upload, stream, short, clip := uniqueID("up"), uniqueID("stream"), uniqueID("short"), uniqueID("clip")

	err := store.SaveChannelVideos(ctx, playlistID, []Video{
		{ID: upload, Title: "Upload", Channel: "RealTalk", State: BroadcastNone, PublishedAt: now.Add(-2 * time.Hour), Duration: 12 * time.Minute, ThumbnailURL: "https://i.ytimg.com/u.jpg"},
		{ID: stream, Title: "Past stream", State: BroadcastLive, StartedAt: now.Add(-time.Hour), EndedAt: now, PublishedAt: now.Add(-time.Hour)},
		{ID: short, Title: "Short", State: BroadcastNone, PublishedAt: now, Duration: 40 * time.Second, Short: true},
		{ID: clip, Title: "Clip", State: BroadcastNone, PublishedAt: now, Duration: time.Minute},
		{ID: uniqueID("odd"), Title: "Odd", State: "premiere"},
	}, now)
	if err != nil {
		t.Fatal(err)
	}

	stored, err := store.StoredChannelVideoIDs(ctx, playlistID, []string{upload, stream, short, "missing"})
	if err != nil || !stored[upload] || !stored[stream] || !stored[short] || stored["missing"] {
		t.Fatalf("stored = %v, %v", stored, err)
	}
	videos, err := store.ChannelVideos(ctx, playlistID, 10)
	if err != nil {
		t.Fatal(err)
	}
	if len(videos) != 2 || videos[0].ID != stream || videos[1].ID != upload {
		t.Fatalf("videos = %+v, want the past stream then the upload", videos)
	}
	if videos[1].Channel != "RealTalk" || videos[1].Duration != 12*time.Minute || videos[1].ThumbnailURL != "https://i.ytimg.com/u.jpg" {
		t.Fatalf("upload = %+v", videos[1])
	}
	if videos[0].EndedAt.IsZero() || !finished(videos[0]) {
		t.Fatalf("stream = %+v, want it finished", videos[0])
	}
}
