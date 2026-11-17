package podcasts

import (
	"context"
	"errors"
	"time"
)

type Show struct {
	ID         string `json:"id"`
	Name       string `json:"name"`
	Note       string `json:"note"`
	Tone       string `json:"tone"`
	Icon       string `json:"icon"`
	FeedURL    string `json:"feed_url"`
	PlaylistID string `json:"playlist_id"`
}

type Episode struct {
	ID          string
	ShowID      string
	Title       string
	Summary     string
	PublishedAt time.Time
	Duration    time.Duration
	AudioURL    string
	Link        string
	Thumbnail   string
}

type BroadcastState string

const (
	BroadcastNone     BroadcastState = "none"
	BroadcastLive     BroadcastState = "live"
	BroadcastUpcoming BroadcastState = "upcoming"
)

type YouTubeVideo struct {
	ID                string
	Title             string
	Description       string
	ChannelTitle      string
	PublishedAt       time.Time
	Duration          time.Duration
	State             BroadcastState
	ThumbnailURL      string
	LargeThumbnailURL string
}

type FeedReader interface {
	Episodes(ctx context.Context, show Show) ([]Episode, error)
}

type PlaylistSource interface {
	PlaylistVideoIDs(ctx context.Context, playlistID string) ([]string, error)
	Videos(ctx context.Context, ids []string) ([]YouTubeVideo, error)
}

type PlaylistStore interface {
	PlaylistSyncedAt(ctx context.Context, playlistID string) (time.Time, error)
	SettledVideoIDs(ctx context.Context, ids []string) (map[string]bool, error)
	SaveVideos(ctx context.Context, videos []YouTubeVideo, fetchedAt time.Time) error
	ReplacePlaylist(ctx context.Context, playlistID string, videoIDs []string, syncedAt time.Time) error
	PlaylistVideos(ctx context.Context, playlistID string, limit int) ([]YouTubeVideo, error)
}

const (
	feedTTL             = time.Hour
	retryAfter          = 10 * time.Minute
	maxFeedBytes        = 16 << 20
	summaryRunes        = 300
	maxPlaylistEpisodes = 200
	youtubePageSize     = 50
	minEpisodeLength    = 3 * time.Minute
	MaxEpisodes         = maxPlaylistEpisodes
)

var (
	ErrUnknownShow      = errors.New("unknown show")
	ErrYouTubeDisabled  = errors.New("youtube: YOUTUBE_API_KEY is not set")
	errUnexpectedStatus = errors.New("unexpected status")
)
