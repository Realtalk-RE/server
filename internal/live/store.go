package live

import (
	"context"
	"encoding/json"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

func ConfigFromEnv() Config {
	return Config{
		APIKey:    strings.TrimSpace(os.Getenv("YOUTUBE_API_KEY")),
		ChannelID: strings.TrimSpace(os.Getenv("YOUTUBE_CHANNEL_ID")),
	}
}

type YouTubeVideoSource struct {
	config      Config
	feedURL     string
	videosURL   string
	channelsURL string
	httpClient  *http.Client

	mu        sync.Mutex
	channelID string
}

func NewYouTubeVideoSource(config Config) *YouTubeVideoSource {
	return &YouTubeVideoSource{
		config:      config,
		feedURL:     "https://www.youtube.com/feeds/videos.xml",
		videosURL:   "https://www.googleapis.com/youtube/v3/videos",
		channelsURL: "https://www.googleapis.com/youtube/v3/channels",
		httpClient:  &http.Client{Timeout: 5 * time.Second},
	}
}

const uploadsPlaylistPrefix = "UU"

func uploadsPlaylistID(channelID string) string {
	return uploadsPlaylistPrefix + strings.TrimPrefix(channelID, "UC")
}

func (source *YouTubeVideoSource) RecentUploads(ctx context.Context) (ChannelUploads, error) {
	if source.config.APIKey == "" || source.config.ChannelID == "" {
		return ChannelUploads{}, nil
	}
	channelID, err := source.resolveChannelID(ctx)
	if err != nil {
		return ChannelUploads{}, err
	}
	uploads, err := source.feedEntries(ctx, url.Values{"channel_id": {channelID}})
	if err != nil {
		return ChannelUploads{}, err
	}
	longForm, err := source.feedEntries(ctx, url.Values{"playlist_id": {longFormPlaylistID(channelID)}})
	if err != nil {
		slog.Warn("Read YouTube long-form uploads feed", "error", err)
	}
	ids, shorts := mergeFeedEntries(uploads, longForm)
	videos := make([]FeedVideo, 0, len(ids))
	for _, id := range ids {
		videos = append(videos, FeedVideo{ID: id, Short: shorts[id]})
	}
	return ChannelUploads{PlaylistID: uploadsPlaylistID(channelID), Videos: videos}, nil
}

type uploadsFeed struct {
	Entries []feedEntry `xml:"entry"`
}

type feedEntry struct {
	VideoID string `xml:"http://www.youtube.com/xml/schemas/2015 videoId"`
	Links   []struct {
		Rel  string `xml:"rel,attr"`
		Href string `xml:"href,attr"`
	} `xml:"link"`
}

func (entry feedEntry) isShort() bool {
	for _, link := range entry.Links {
		if link.Rel == "alternate" && strings.Contains(link.Href, "/shorts/") {
			return true
		}
	}
	return false
}

const longFormPlaylistPrefix = "UULF"

func longFormPlaylistID(channelID string) string {
	return longFormPlaylistPrefix + strings.TrimPrefix(channelID, "UC")
}

const maxVideosPerLookup = 50

func mergeFeedEntries(feeds ...[]feedEntry) ([]string, map[string]bool) {
	seen := map[string]bool{}
	shorts := map[string]bool{}
	var ids []string
	for _, entries := range feeds {
		for _, entry := range entries {
			if entry.VideoID == "" || seen[entry.VideoID] || len(ids) == maxVideosPerLookup {
				continue
			}
			seen[entry.VideoID] = true
			ids = append(ids, entry.VideoID)
			if entry.isShort() {
				shorts[entry.VideoID] = true
			}
		}
	}
	return ids, shorts
}

func isChannelID(value string) bool {
	return len(value) == 24 && strings.HasPrefix(value, "UC")
}

func (source *YouTubeVideoSource) resolveChannelID(ctx context.Context) (string, error) {
	if isChannelID(source.config.ChannelID) {
		return source.config.ChannelID, nil
	}
	source.mu.Lock()
	defer source.mu.Unlock()
	if source.channelID != "" {
		return source.channelID, nil
	}
	query := url.Values{
		"part":      {"id"},
		"forHandle": {"@" + strings.TrimPrefix(source.config.ChannelID, "@")},
		"key":       {source.config.APIKey},
	}
	body, err := source.get(ctx, source.channelsURL+"?"+query.Encode())
	if err != nil {
		return "", fmt.Errorf("youtube channels.list: %w", err)
	}
	var response struct {
		Items []struct {
			ID string `json:"id"`
		} `json:"items"`
	}
	if err := json.Unmarshal(body, &response); err != nil {
		return "", fmt.Errorf("decode youtube channels.list: %w", err)
	}
	if len(response.Items) == 0 || response.Items[0].ID == "" {
		return "", errUnknownChannel
	}
	source.channelID = response.Items[0].ID
	return source.channelID, nil
}

func (source *YouTubeVideoSource) feedEntries(ctx context.Context, query url.Values) ([]feedEntry, error) {
	body, err := source.get(ctx, source.feedURL+"?"+query.Encode())
	if err != nil {
		return nil, fmt.Errorf("youtube uploads feed: %w", err)
	}
	var feed uploadsFeed
	if err := xml.Unmarshal(body, &feed); err != nil {
		return nil, fmt.Errorf("decode youtube uploads feed: %w", err)
	}
	return feed.Entries, nil
}

type videosResponse struct {
	Items []struct {
		ID      string `json:"id"`
		Snippet struct {
			Title                string `json:"title"`
			ChannelTitle         string `json:"channelTitle"`
			PublishedAt          string `json:"publishedAt"`
			LiveBroadcastContent string `json:"liveBroadcastContent"`
			Thumbnails           map[string]struct {
				URL string `json:"url"`
			} `json:"thumbnails"`
		} `json:"snippet"`
		LiveStreamingDetails *struct {
			ActualStartTime   string `json:"actualStartTime"`
			ActualEndTime     string `json:"actualEndTime"`
			ConcurrentViewers string `json:"concurrentViewers"`
		} `json:"liveStreamingDetails"`
		ContentDetails struct {
			Duration string `json:"duration"`
		} `json:"contentDetails"`
	} `json:"items"`
}

func parseISODuration(value string) time.Duration {
	if !strings.HasPrefix(value, "P") {
		return 0
	}
	var total time.Duration
	number := 0
	inTime := false
	for _, char := range value[1:] {
		switch {
		case char >= '0' && char <= '9':
			number = number*10 + int(char-'0')
		case char == 'T':
			inTime = true
		case char == 'D' && !inTime:
			total += time.Duration(number) * 24 * time.Hour
			number = 0
		case char == 'H' && inTime:
			total += time.Duration(number) * time.Hour
			number = 0
		case char == 'M' && inTime:
			total += time.Duration(number) * time.Minute
			number = 0
		case char == 'S' && inTime:
			total += time.Duration(number) * time.Second
			number = 0
		default:
			return 0
		}
	}
	return total
}

func (source *YouTubeVideoSource) Videos(ctx context.Context, ids []string) ([]Video, error) {
	query := url.Values{
		"part": {"snippet,liveStreamingDetails,contentDetails"},
		"id":   {strings.Join(ids, ",")},
		"key":  {source.config.APIKey},
	}
	body, err := source.get(ctx, source.videosURL+"?"+query.Encode())
	if err != nil {
		return nil, fmt.Errorf("youtube videos.list: %w", err)
	}
	var response videosResponse
	if err := json.Unmarshal(body, &response); err != nil {
		return nil, fmt.Errorf("decode youtube videos.list: %w", err)
	}
	videos := make([]Video, 0, len(response.Items))
	for _, item := range response.Items {
		video := Video{
			ID:      item.ID,
			Title:   item.Snippet.Title,
			Channel: item.Snippet.ChannelTitle,
			State:   BroadcastState(item.Snippet.LiveBroadcastContent),
		}
		video.PublishedAt, _ = time.Parse(time.RFC3339, item.Snippet.PublishedAt)
		video.Duration = parseISODuration(item.ContentDetails.Duration)
		video.ThumbnailURL = firstThumbnail(item.Snippet.Thumbnails, "medium", "high", "default")
		video.LargeThumbnailURL = firstThumbnail(item.Snippet.Thumbnails, "maxres", "standard", "high", "medium", "default")
		if details := item.LiveStreamingDetails; details != nil {
			video.StartedAt, _ = time.Parse(time.RFC3339, details.ActualStartTime)
			video.EndedAt, _ = time.Parse(time.RFC3339, details.ActualEndTime)
			video.Viewers, _ = strconv.ParseInt(details.ConcurrentViewers, 10, 64)
		}
		videos = append(videos, video)
	}
	return videos, nil
}

var (
	errUnexpectedStatus = errors.New("unexpected status")
	errUnknownChannel   = errors.New("youtube: no channel matches YOUTUBE_CHANNEL_ID")
)

func (source *YouTubeVideoSource) get(ctx context.Context, rawURL string) ([]byte, error) {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, rawURL, nil)
	if err != nil {
		return nil, err
	}
	response, err := source.httpClient.Do(request)
	if err != nil {
		return nil, err
	}
	defer func() { _ = response.Body.Close() }()
	if response.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("%w %d", errUnexpectedStatus, response.StatusCode)
	}
	return io.ReadAll(io.LimitReader(response.Body, 2<<20))
}

func firstThumbnail(thumbnails map[string]struct {
	URL string `json:"url"`
}, sizes ...string) string {
	for _, size := range sizes {
		if thumb, ok := thumbnails[size]; ok && strings.HasPrefix(thumb.URL, "https://") {
			return thumb.URL
		}
	}
	return ""
}

type PostgresLiveStore struct{ DB *pgxpool.Pool }

func NewPostgresLiveStore(pool *pgxpool.Pool) *PostgresLiveStore {
	return &PostgresLiveStore{DB: pool}
}

func (store *PostgresLiveStore) StoredChannelVideoIDs(ctx context.Context, playlistID string, ids []string) (map[string]bool, error) {
	stored := map[string]bool{}
	if len(ids) == 0 {
		return stored, nil
	}
	rows, err := store.DB.Query(ctx, `
		SELECT video_id FROM app.youtube_playlist_videos
		WHERE playlist_id = $1 AND video_id = ANY($2)`, playlistID, ids)
	if err != nil {
		return nil, fmt.Errorf("read stored channel videos: %w", err)
	}
	found, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		return nil, fmt.Errorf("read stored channel videos: %w", err)
	}
	for _, id := range found {
		stored[id] = true
	}
	return stored, nil
}

const upsertChannelVideoSQL = `
	INSERT INTO app.youtube_videos (video_id, title, channel_title, published_at, duration_seconds,
		broadcast_state, started_at, ended_at, is_short, thumbnail_url, large_thumbnail_url, fetched_at)
	VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
	ON CONFLICT (video_id) DO UPDATE SET
		title = EXCLUDED.title,
		channel_title = EXCLUDED.channel_title,
		published_at = EXCLUDED.published_at,
		duration_seconds = EXCLUDED.duration_seconds,
		broadcast_state = EXCLUDED.broadcast_state,
		started_at = EXCLUDED.started_at,
		ended_at = EXCLUDED.ended_at,
		is_short = app.youtube_videos.is_short OR EXCLUDED.is_short,
		thumbnail_url = EXCLUDED.thumbnail_url,
		large_thumbnail_url = EXCLUDED.large_thumbnail_url,
		fetched_at = EXCLUDED.fetched_at`

const insertChannelMembershipSQL = `
	INSERT INTO app.youtube_playlist_videos (playlist_id, video_id) VALUES ($1, $2)
	ON CONFLICT (playlist_id, video_id) DO NOTHING`

const maxStoredTitleRunes = 500

func (store *PostgresLiveStore) SaveChannelVideos(ctx context.Context, playlistID string, videos []Video, fetchedAt time.Time) error {
	batch := &pgx.Batch{}
	for _, video := range videos {
		if !storableState(video.State) || video.ID == "" {
			continue
		}
		batch.Queue(upsertChannelVideoSQL, video.ID, truncateRunes(video.Title, maxStoredTitleRunes),
			truncateRunes(video.Channel, maxStoredTitleRunes), nullableTime(video.PublishedAt),
			int(video.Duration/time.Second), string(video.State), nullableTime(video.StartedAt),
			nullableTime(video.EndedAt), video.Short, video.ThumbnailURL, video.LargeThumbnailURL, fetchedAt)
		batch.Queue(insertChannelMembershipSQL, playlistID, video.ID)
	}
	if batch.Len() == 0 {
		return nil
	}
	err := pgx.BeginFunc(ctx, store.DB, func(tx pgx.Tx) error {
		return tx.SendBatch(ctx, batch).Close()
	})
	if err != nil {
		return fmt.Errorf("save channel videos: %w", err)
	}
	return nil
}

func (store *PostgresLiveStore) ChannelVideos(ctx context.Context, playlistID string, limit int) ([]Video, error) {
	rows, err := store.DB.Query(ctx, `
		SELECT v.video_id, v.title, v.channel_title, v.broadcast_state, v.started_at, v.ended_at,
			v.thumbnail_url, v.large_thumbnail_url, v.published_at, v.duration_seconds, v.is_short
		FROM app.youtube_playlist_videos p
		JOIN app.youtube_videos v ON v.video_id = p.video_id
		WHERE p.playlist_id = $1
		  AND NOT v.is_short
		  AND (v.duration_seconds = 0 OR v.duration_seconds >= $3)
		  AND (v.broadcast_state = 'none' OR (v.broadcast_state = 'live' AND v.ended_at IS NOT NULL))
		ORDER BY v.published_at DESC NULLS LAST, v.video_id
		LIMIT $2`, playlistID, limit, int(minLongFormDuration/time.Second))
	if err != nil {
		return nil, fmt.Errorf("read channel videos: %w", err)
	}
	videos, err := pgx.CollectRows(rows, func(row pgx.CollectableRow) (Video, error) {
		var video Video
		var state string
		var started, ended, published *time.Time
		var seconds int
		err := row.Scan(&video.ID, &video.Title, &video.Channel, &state, &started, &ended,
			&video.ThumbnailURL, &video.LargeThumbnailURL, &published, &seconds, &video.Short)
		video.State = BroadcastState(state)
		video.StartedAt, video.EndedAt, video.PublishedAt = timeOrZero(started), timeOrZero(ended), timeOrZero(published)
		video.Duration = time.Duration(seconds) * time.Second
		return video, err
	})
	if err != nil {
		return nil, fmt.Errorf("read channel videos: %w", err)
	}
	return videos, nil
}

func storableState(state BroadcastState) bool {
	return state == BroadcastNone || state == BroadcastLive || state == BroadcastUpcoming
}

func truncateRunes(value string, limit int) string {
	runes := []rune(value)
	if len(runes) <= limit {
		return value
	}
	return string(runes[:limit])
}

func nullableTime(value time.Time) *time.Time {
	if value.IsZero() {
		return nil
	}
	return &value
}

func timeOrZero(value *time.Time) time.Time {
	if value == nil {
		return time.Time{}
	}
	return *value
}
