package podcasts

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type RSSReader struct{ httpClient *http.Client }

func NewRSSReader() *RSSReader {
	return &RSSReader{httpClient: &http.Client{Timeout: 20 * time.Second}}
}

func (reader *RSSReader) Episodes(ctx context.Context, show Show) ([]Episode, error) {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, show.FeedURL, nil)
	if err != nil {
		return nil, err
	}
	response, err := reader.httpClient.Do(request)
	if err != nil {
		return nil, fmt.Errorf("download feed: %w", err)
	}
	defer func() { _ = response.Body.Close() }()
	if response.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("download feed: %w %d", errUnexpectedStatus, response.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(response.Body, maxFeedBytes))
	if err != nil {
		return nil, fmt.Errorf("read feed: %w", err)
	}
	return parseRSS(body, show.ID)
}

type YouTubePlaylistReader struct {
	apiKey     string
	baseURL    string
	httpClient *http.Client
}

func NewYouTubePlaylistReader(apiKey string) *YouTubePlaylistReader {
	return &YouTubePlaylistReader{
		apiKey:     strings.TrimSpace(apiKey),
		baseURL:    "https://www.googleapis.com/youtube/v3",
		httpClient: &http.Client{Timeout: 10 * time.Second},
	}
}

func YouTubeAPIKeyFromEnv() string {
	return os.Getenv("YOUTUBE_API_KEY")
}

type playlistItemsResponse struct {
	NextPageToken string `json:"nextPageToken"`
	Items         []struct {
		ContentDetails struct {
			VideoID string `json:"videoId"`
		} `json:"contentDetails"`
		Status struct {
			PrivacyStatus string `json:"privacyStatus"`
		} `json:"status"`
	} `json:"items"`
}

func (reader *YouTubePlaylistReader) PlaylistVideoIDs(ctx context.Context, playlistID string) ([]string, error) {
	if reader.apiKey == "" {
		return nil, ErrYouTubeDisabled
	}
	seen := map[string]bool{}
	var ids []string
	pageToken := ""
	for len(ids) < maxPlaylistEpisodes {
		query := url.Values{
			"part":       {"contentDetails,status"},
			"playlistId": {playlistID},
			"maxResults": {strconv.Itoa(youtubePageSize)},
			"key":        {reader.apiKey},
		}
		if pageToken != "" {
			query.Set("pageToken", pageToken)
		}
		var page playlistItemsResponse
		if err := reader.getJSON(ctx, "/playlistItems", query, &page); err != nil {
			return nil, fmt.Errorf("youtube playlistItems.list: %w", err)
		}
		for _, item := range page.Items {
			id := item.ContentDetails.VideoID
			if id == "" || seen[id] || item.Status.PrivacyStatus != "public" || len(ids) == maxPlaylistEpisodes {
				continue
			}
			seen[id] = true
			ids = append(ids, id)
		}
		if page.NextPageToken == "" {
			break
		}
		pageToken = page.NextPageToken
	}
	return ids, nil
}

type videosResponse struct {
	Items []struct {
		ID      string `json:"id"`
		Snippet struct {
			Title                string `json:"title"`
			Description          string `json:"description"`
			ChannelTitle         string `json:"channelTitle"`
			PublishedAt          string `json:"publishedAt"`
			LiveBroadcastContent string `json:"liveBroadcastContent"`
			Thumbnails           map[string]struct {
				URL string `json:"url"`
			} `json:"thumbnails"`
		} `json:"snippet"`
		ContentDetails struct {
			Duration string `json:"duration"`
		} `json:"contentDetails"`
	} `json:"items"`
}

const (
	maxStoredTitleRunes       = 500
	maxStoredDescriptionRunes = 10000
)

func (reader *YouTubePlaylistReader) Videos(ctx context.Context, ids []string) ([]YouTubeVideo, error) {
	if reader.apiKey == "" {
		return nil, ErrYouTubeDisabled
	}
	query := url.Values{
		"part": {"snippet,contentDetails"},
		"id":   {strings.Join(ids, ",")},
		"key":  {reader.apiKey},
	}
	var response videosResponse
	if err := reader.getJSON(ctx, "/videos", query, &response); err != nil {
		return nil, fmt.Errorf("youtube videos.list: %w", err)
	}
	videos := make([]YouTubeVideo, 0, len(response.Items))
	for _, item := range response.Items {
		state, ok := knownBroadcastState(item.Snippet.LiveBroadcastContent)
		if !ok || item.ID == "" {
			continue
		}
		thumbnails := map[string]string{}
		for size, thumb := range item.Snippet.Thumbnails {
			thumbnails[size] = thumb.URL
		}
		published, _ := time.Parse(time.RFC3339, item.Snippet.PublishedAt)
		videos = append(videos, YouTubeVideo{
			ID:                item.ID,
			Title:             truncateRunes(item.Snippet.Title, maxStoredTitleRunes),
			Description:       truncateRunes(item.Snippet.Description, maxStoredDescriptionRunes),
			ChannelTitle:      truncateRunes(item.Snippet.ChannelTitle, maxStoredTitleRunes),
			PublishedAt:       published,
			Duration:          parseISODuration(item.ContentDetails.Duration),
			State:             state,
			ThumbnailURL:      firstThumbnail(thumbnails, "medium", "high", "default"),
			LargeThumbnailURL: firstThumbnail(thumbnails, "maxres", "standard", "high", "medium", "default"),
		})
	}
	return videos, nil
}

func truncateRunes(value string, limit int) string {
	runes := []rune(value)
	if len(runes) <= limit {
		return value
	}
	return string(runes[:limit])
}

func (reader *YouTubePlaylistReader) getJSON(ctx context.Context, path string, query url.Values, into any) error {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, reader.baseURL+path+"?"+query.Encode(), nil)
	if err != nil {
		return err
	}
	response, err := reader.httpClient.Do(request)
	if err != nil {
		return err
	}
	defer func() { _ = response.Body.Close() }()
	if response.StatusCode != http.StatusOK {
		return fmt.Errorf("%w %d", errUnexpectedStatus, response.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(response.Body, maxFeedBytes))
	if err != nil {
		return err
	}
	return json.Unmarshal(body, into)
}

type PostgresPodcastStore struct{ DB *pgxpool.Pool }

func NewPostgresPodcastStore(pool *pgxpool.Pool) *PostgresPodcastStore {
	return &PostgresPodcastStore{DB: pool}
}

func (store *PostgresPodcastStore) PlaylistSyncedAt(ctx context.Context, playlistID string) (time.Time, error) {
	var syncedAt time.Time
	err := store.DB.QueryRow(ctx,
		`SELECT synced_at FROM app.youtube_playlist_syncs WHERE playlist_id = $1`, playlistID).Scan(&syncedAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return time.Time{}, nil
	}
	if err != nil {
		return time.Time{}, fmt.Errorf("read playlist sync time: %w", err)
	}
	return syncedAt, nil
}

func (store *PostgresPodcastStore) SettledVideoIDs(ctx context.Context, ids []string) (map[string]bool, error) {
	settled := map[string]bool{}
	if len(ids) == 0 {
		return settled, nil
	}
	rows, err := store.DB.Query(ctx,
		`SELECT video_id FROM app.youtube_videos WHERE video_id = ANY($1) AND broadcast_state = 'none'`, ids)
	if err != nil {
		return nil, fmt.Errorf("read stored videos: %w", err)
	}
	found, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		return nil, fmt.Errorf("read stored videos: %w", err)
	}
	for _, id := range found {
		settled[id] = true
	}
	return settled, nil
}

const upsertPlaylistVideoSQL = `
	INSERT INTO app.youtube_videos (video_id, title, description, channel_title, published_at,
		duration_seconds, broadcast_state, thumbnail_url, large_thumbnail_url, fetched_at)
	VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
	ON CONFLICT (video_id) DO UPDATE SET
		title = EXCLUDED.title,
		description = EXCLUDED.description,
		channel_title = EXCLUDED.channel_title,
		published_at = EXCLUDED.published_at,
		duration_seconds = EXCLUDED.duration_seconds,
		broadcast_state = EXCLUDED.broadcast_state,
		thumbnail_url = EXCLUDED.thumbnail_url,
		large_thumbnail_url = EXCLUDED.large_thumbnail_url,
		fetched_at = EXCLUDED.fetched_at`

func (store *PostgresPodcastStore) SaveVideos(ctx context.Context, videos []YouTubeVideo, fetchedAt time.Time) error {
	if len(videos) == 0 {
		return nil
	}
	batch := &pgx.Batch{}
	for _, video := range videos {
		batch.Queue(upsertPlaylistVideoSQL, video.ID, video.Title, video.Description, video.ChannelTitle,
			nullableTime(video.PublishedAt), int(video.Duration/time.Second), string(video.State),
			video.ThumbnailURL, video.LargeThumbnailURL, fetchedAt)
	}
	if err := store.DB.SendBatch(ctx, batch).Close(); err != nil {
		return fmt.Errorf("save videos: %w", err)
	}
	return nil
}

func (store *PostgresPodcastStore) ReplacePlaylist(ctx context.Context, playlistID string, videoIDs []string, syncedAt time.Time) error {
	err := pgx.BeginFunc(ctx, store.DB, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx,
			`DELETE FROM app.youtube_playlist_videos WHERE playlist_id = $1 AND NOT (video_id = ANY($2))`,
			playlistID, videoIDs); err != nil {
			return err
		}
		if _, err := tx.Exec(ctx, `
			INSERT INTO app.youtube_playlist_videos (playlist_id, video_id)
			SELECT $1, video_id FROM app.youtube_videos WHERE video_id = ANY($2)
			ON CONFLICT (playlist_id, video_id) DO NOTHING`, playlistID, videoIDs); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO app.youtube_playlist_syncs (playlist_id, synced_at) VALUES ($1, $2)
			ON CONFLICT (playlist_id) DO UPDATE SET synced_at = EXCLUDED.synced_at`, playlistID, syncedAt)
		return err
	})
	if err != nil {
		return fmt.Errorf("save playlist %s: %w", playlistID, err)
	}
	return nil
}

func (store *PostgresPodcastStore) PlaylistVideos(ctx context.Context, playlistID string, limit int) ([]YouTubeVideo, error) {
	rows, err := store.DB.Query(ctx, `
		SELECT v.video_id, v.title, v.description, v.channel_title, v.published_at, v.duration_seconds,
			v.broadcast_state, v.thumbnail_url, v.large_thumbnail_url
		FROM app.youtube_playlist_videos p
		JOIN app.youtube_videos v ON v.video_id = p.video_id
		WHERE p.playlist_id = $1
		ORDER BY v.published_at DESC NULLS LAST, v.video_id
		LIMIT $2`, playlistID, limit)
	if err != nil {
		return nil, fmt.Errorf("read playlist %s: %w", playlistID, err)
	}
	videos, err := pgx.CollectRows(rows, func(row pgx.CollectableRow) (YouTubeVideo, error) {
		var video YouTubeVideo
		var published *time.Time
		var seconds int
		var state string
		err := row.Scan(&video.ID, &video.Title, &video.Description, &video.ChannelTitle, &published, &seconds,
			&state, &video.ThumbnailURL, &video.LargeThumbnailURL)
		if published != nil {
			video.PublishedAt = *published
		}
		video.Duration = time.Duration(seconds) * time.Second
		video.State = BroadcastState(state)
		return video, err
	})
	if err != nil {
		return nil, fmt.Errorf("read playlist %s: %w", playlistID, err)
	}
	return videos, nil
}

func nullableTime(value time.Time) *time.Time {
	if value.IsZero() {
		return nil
	}
	return &value
}
