// Package live answers one question for the web app's masthead: is the
// channel live on YouTube right now, and if so, with what stream.
package live

import (
	"context"
	"time"
)

// Config is the YouTube channel to watch. Both values are optional: with
// either missing, the channel is always reported as not live, so the web app
// simply hides its live banner.
type Config struct {
	APIKey    string
	ChannelID string
}

// BroadcastState is YouTube's snippet.liveBroadcastContent for a video.
type BroadcastState string

const (
	BroadcastLive     BroadcastState = "live"
	BroadcastUpcoming BroadcastState = "upcoming"
	BroadcastNone     BroadcastState = "none"
)

// Video is the slice of a YouTube video resource this package reads.
type Video struct {
	ID           string
	Title        string
	Channel      string
	State        BroadcastState
	StartedAt    time.Time // zero until the stream actually starts
	EndedAt      time.Time // zero while it is still running
	Viewers      int64     // concurrent viewers while live, else 0
	ThumbnailURL string
	PublishedAt  time.Time
	Duration     time.Duration // 0 while live or when YouTube doesn't say
}

// VideoItem is one entry of GET /api/v1/videos: a finished video on the
// channel (uploads and past streams, never one that is live or scheduled).
type VideoItem struct {
	ID          string `json:"id"`
	Title       string `json:"title"`
	URL         string `json:"url"`
	Thumbnail   string `json:"thumbnail"`
	Duration    string `json:"duration"`     // "12:48", "1:02:05"; "" when unknown
	PublishedAt string `json:"published_at"` // RFC 3339; "" when unknown
}

// Status is what GET /api/v1/live returns. Live false means "show nothing".
type Status struct {
	Live      bool   `json:"live"`
	Title     string `json:"title,omitempty"`
	Channel   string `json:"channel,omitempty"`
	URL       string `json:"url,omitempty"`
	Viewers   int64  `json:"viewers,omitempty"`
	Thumbnail string `json:"thumbnail,omitempty"`
}

// VideoSource lists the channel's most recent videos (live streams
// included), newest first.
type VideoSource interface {
	RecentVideos(ctx context.Context) ([]Video, error)
}
