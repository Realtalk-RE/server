package podcasts

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"strings"
	"time"
)

const (
	maxPlaylistEpisodes = 200
	youtubePageSize     = 50
	minEpisodeLength    = 3 * time.Minute
)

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

func (reader *YouTubePlaylistReader) Episodes(ctx context.Context, show Show) ([]Episode, error) {
	if reader.apiKey == "" {
		return nil, nil
	}
	ids, err := reader.playlistVideoIDs(ctx, show.PlaylistID)
	if err != nil {
		return nil, err
	}
	episodes := make([]Episode, 0, len(ids))
	for start := 0; start < len(ids); start += youtubePageSize {
		end := min(start+youtubePageSize, len(ids))
		batch, err := reader.videos(ctx, show.ID, ids[start:end])
		if err != nil {
			return nil, err
		}
		episodes = append(episodes, batch...)
	}
	return episodes, nil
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

func (reader *YouTubePlaylistReader) playlistVideoIDs(ctx context.Context, playlistID string) ([]string, error) {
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

func (reader *YouTubePlaylistReader) videos(ctx context.Context, showID string, ids []string) ([]Episode, error) {
	query := url.Values{
		"part": {"snippet,contentDetails"},
		"id":   {strings.Join(ids, ",")},
		"key":  {reader.apiKey},
	}
	var response videosResponse
	if err := reader.getJSON(ctx, "/videos", query, &response); err != nil {
		return nil, fmt.Errorf("youtube videos.list: %w", err)
	}
	episodes := make([]Episode, 0, len(response.Items))
	for _, item := range response.Items {
		duration := parseISODuration(item.ContentDetails.Duration)
		if item.Snippet.LiveBroadcastContent != "none" || duration < minEpisodeLength {
			continue
		}
		published, _ := time.Parse(time.RFC3339, item.Snippet.PublishedAt)
		episodes = append(episodes, Episode{
			ID:          item.ID,
			ShowID:      showID,
			Title:       strings.TrimSpace(item.Snippet.Title),
			Summary:     plainText(firstParagraph(item.Snippet.Description), summaryRunes),
			PublishedAt: published,
			Duration:    duration,
			Link:        "https://www.youtube.com/watch?v=" + item.ID,
			Thumbnail:   bestThumbnail(item.Snippet.Thumbnails),
		})
	}
	return episodes, nil
}

func bestThumbnail(thumbnails map[string]struct {
	URL string `json:"url"`
}) string {
	for _, size := range []string{"maxres", "standard", "high", "medium", "default"} {
		if thumb, ok := thumbnails[size]; ok && thumb.URL != "" {
			return thumb.URL
		}
	}
	return ""
}

func firstParagraph(text string) string {
	text = strings.TrimSpace(text)
	if index := strings.Index(text, "\n\n"); index >= 0 {
		return text[:index]
	}
	return text
}

func parseISODuration(value string) time.Duration {
	value = strings.TrimPrefix(value, "P")
	var total time.Duration
	number := 0
	for _, r := range value {
		switch {
		case r >= '0' && r <= '9':
			number = number*10 + int(r-'0')
		case r == 'D':
			total += time.Duration(number) * 24 * time.Hour
			number = 0
		case r == 'H':
			total += time.Duration(number) * time.Hour
			number = 0
		case r == 'M':
			total += time.Duration(number) * time.Minute
			number = 0
		case r == 'S':
			total += time.Duration(number) * time.Second
			number = 0
		case r == 'T':
			number = 0
		default:
			return 0
		}
	}
	return total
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
		return fmt.Errorf("status %d", response.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(response.Body, maxFeedBytes))
	if err != nil {
		return err
	}
	return json.Unmarshal(body, into)
}

type SourceReader struct {
	rss     FeedReader
	youtube FeedReader
}

func NewSourceReader(rss, youtube FeedReader) *SourceReader {
	return &SourceReader{rss: rss, youtube: youtube}
}

func (reader *SourceReader) Episodes(ctx context.Context, show Show) ([]Episode, error) {
	if show.PlaylistID != "" {
		return reader.youtube.Episodes(ctx, show)
	}
	return reader.rss.Episodes(ctx, show)
}
