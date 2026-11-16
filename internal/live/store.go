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
)

// ConfigFromEnv reads YOUTUBE_API_KEY and YOUTUBE_CHANNEL_ID. Neither is
// required; see Config. YOUTUBE_CHANNEL_ID may be the channel's UC… id or its
// @handle (with or without the @).
func ConfigFromEnv() Config {
	return Config{
		APIKey:    strings.TrimSpace(os.Getenv("YOUTUBE_API_KEY")),
		ChannelID: strings.TrimSpace(os.Getenv("YOUTUBE_CHANNEL_ID")),
	}
}

// YouTubeVideoSource finds a channel's recent videos in two cheap steps: the
// channel's public uploads feed (no key, no quota) for the latest video ids,
// then one Data API videos.list call (1 quota unit) for their live state.
// search.list?eventType=live would answer directly but costs 100 units a
// call, which a once-a-minute poll can't afford on the default quota.
type YouTubeVideoSource struct {
	config      Config
	feedURL     string
	videosURL   string
	channelsURL string
	httpClient  *http.Client

	mu        sync.Mutex
	channelID string // config.ChannelID resolved to a UC… id, once known
}

// NewYouTubeVideoSource returns a source for config's channel.
func NewYouTubeVideoSource(config Config) *YouTubeVideoSource {
	return &YouTubeVideoSource{
		config:      config,
		feedURL:     "https://www.youtube.com/feeds/videos.xml",
		videosURL:   "https://www.googleapis.com/youtube/v3/videos",
		channelsURL: "https://www.googleapis.com/youtube/v3/channels",
		httpClient:  &http.Client{Timeout: 5 * time.Second},
	}
}

// RecentVideos returns the channel's latest videos with their live state.
func (source *YouTubeVideoSource) RecentVideos(ctx context.Context) ([]Video, error) {
	if source.config.APIKey == "" || source.config.ChannelID == "" {
		return nil, nil
	}
	channelID, err := source.resolveChannelID(ctx)
	if err != nil {
		return nil, err
	}
	uploads, err := source.feedEntries(ctx, url.Values{"channel_id": {channelID}})
	if err != nil {
		return nil, err
	}
	longForm, err := source.feedEntries(ctx, url.Values{"playlist_id": {longFormPlaylistID(channelID)}})
	if err != nil {
		slog.Warn("Read YouTube long-form uploads feed", "error", err)
	}
	ids, shorts := mergeFeedEntries(uploads, longForm)
	if len(ids) == 0 {
		return nil, nil
	}
	videos, err := source.videos(ctx, ids)
	if err != nil {
		return nil, err
	}
	for index := range videos {
		videos[index].Short = shorts[videos[index].ID]
	}
	return videos, nil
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

// isChannelID reports whether value is already a channel id (UC + 22 chars)
// rather than a handle.
func isChannelID(value string) bool {
	return len(value) == 24 && strings.HasPrefix(value, "UC")
}

// resolveChannelID turns a configured @handle into the channel's UC… id with
// one channels.list call (1 quota unit), cached for the life of the process.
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
			Duration string `json:"duration"` // ISO 8601, "PT12M48S"
		} `json:"contentDetails"`
	} `json:"items"`
}

// parseISODuration reads YouTube's ISO 8601 durations ("PT1H2M5S",
// "P1DT2H"). Anything it can't read is 0.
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

func (source *YouTubeVideoSource) videos(ctx context.Context, ids []string) ([]Video, error) {
	query := url.Values{
		// contentDetails (duration) rides on the same call: still 1 quota unit.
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
		for _, size := range []string{"medium", "high", "default"} {
			if thumb, ok := item.Snippet.Thumbnails[size]; ok && thumb.URL != "" {
				video.ThumbnailURL = thumb.URL
				break
			}
		}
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
		// The URL carries the API key, so it never goes into the error.
		return nil, fmt.Errorf("%w %d", errUnexpectedStatus, response.StatusCode)
	}
	return io.ReadAll(io.LimitReader(response.Body, 2<<20))
}
