package live

import (
	"context"
	"time"
)

type Config struct {
	APIKey    string
	ChannelID string
}

type BroadcastState string

const (
	BroadcastLive     BroadcastState = "live"
	BroadcastUpcoming BroadcastState = "upcoming"
	BroadcastNone     BroadcastState = "none"
)

type Video struct {
	ID                string
	Title             string
	Channel           string
	State             BroadcastState
	StartedAt         time.Time
	EndedAt           time.Time
	Viewers           int64
	ThumbnailURL      string
	LargeThumbnailURL string
	PublishedAt       time.Time
	Duration          time.Duration
	Short             bool
}

type FeedVideo struct {
	ID    string
	Short bool
}

type ChannelUploads struct {
	PlaylistID string
	Videos     []FeedVideo
}

type VideoItem struct {
	ID          string `json:"id"`
	Title       string `json:"title"`
	URL         string `json:"url"`
	Thumbnail   string `json:"thumbnail"`
	Duration    string `json:"duration"`
	PublishedAt string `json:"published_at"`
}

type Status struct {
	Live      bool   `json:"live"`
	Title     string `json:"title,omitempty"`
	Channel   string `json:"channel,omitempty"`
	URL       string `json:"url,omitempty"`
	Viewers   int64  `json:"viewers,omitempty"`
	Thumbnail string `json:"thumbnail,omitempty"`
}

type VideoSource interface {
	RecentUploads(ctx context.Context) (ChannelUploads, error)
	Videos(ctx context.Context, ids []string) ([]Video, error)
}

type ChannelVideoStore interface {
	StoredChannelVideoIDs(ctx context.Context, playlistID string, ids []string) (map[string]bool, error)
	SaveChannelVideos(ctx context.Context, playlistID string, videos []Video, fetchedAt time.Time) error
	ChannelVideos(ctx context.Context, playlistID string, limit int) ([]Video, error)
}
