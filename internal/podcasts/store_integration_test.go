package podcasts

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

func uniqueVideoID(prefix string) string {
	return prefix + "_" + strings.ReplaceAll(uuid.NewString()[:8], "-", "")
}

func TestPodcastStoreRoundTripsAPlaylist(t *testing.T) {
	pool, ctx := integrationPool(t)
	store := NewPostgresPodcastStore(pool)
	playlistID := uniqueVideoID("PL")
	day := time.Date(2026, 11, 10, 12, 0, 0, 0, time.UTC)
	older, newer, upcoming := uniqueVideoID("old"), uniqueVideoID("new"), uniqueVideoID("soon")

	if synced, err := store.PlaylistSyncedAt(ctx, playlistID); err != nil || !synced.IsZero() {
		t.Fatalf("never-synced playlist = %v, %v", synced, err)
	}
	err := store.SaveVideos(ctx, []YouTubeVideo{
		{ID: older, Title: "Older", Description: "First.", PublishedAt: day, Duration: 40 * time.Minute, State: BroadcastNone, LargeThumbnailURL: "https://i.ytimg.com/o.jpg"},
		{ID: newer, Title: "Newer", PublishedAt: day.Add(time.Hour), Duration: 30 * time.Minute, State: BroadcastNone},
		{ID: upcoming, Title: "Soon", State: BroadcastUpcoming},
	}, day)
	if err != nil {
		t.Fatal(err)
	}
	if err := store.ReplacePlaylist(ctx, playlistID, []string{older, newer, upcoming, "never-saved"}, day); err != nil {
		t.Fatal(err)
	}

	settled, err := store.SettledVideoIDs(ctx, []string{older, newer, upcoming})
	if err != nil || !settled[older] || !settled[newer] || settled[upcoming] {
		t.Fatalf("settled = %v, %v; want both uploads but not the scheduled stream", settled, err)
	}
	videos, err := store.PlaylistVideos(ctx, playlistID, 10)
	if err != nil {
		t.Fatal(err)
	}
	if len(videos) != 3 || videos[0].ID != newer || videos[1].ID != older || videos[2].ID != upcoming {
		t.Fatalf("videos = %+v, want newest first with the undated stream last", videos)
	}
	if videos[1].Description != "First." || videos[1].Duration != 40*time.Minute || videos[1].LargeThumbnailURL != "https://i.ytimg.com/o.jpg" {
		t.Fatalf("older = %+v", videos[1])
	}

	later := day.Add(2 * time.Hour)
	if err := store.ReplacePlaylist(ctx, playlistID, []string{newer}, later); err != nil {
		t.Fatal(err)
	}
	videos, err = store.PlaylistVideos(ctx, playlistID, 10)
	if err != nil || len(videos) != 1 || videos[0].ID != newer {
		t.Fatalf("after removal videos = %+v, %v", videos, err)
	}
	if synced, err := store.PlaylistSyncedAt(ctx, playlistID); err != nil || !synced.Equal(later) {
		t.Fatalf("synced = %v, %v; want %v", synced, err, later)
	}
}
