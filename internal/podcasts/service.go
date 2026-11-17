package podcasts

import (
	"context"
	_ "embed"
	"encoding/json"
	"encoding/xml"
	"errors"
	"fmt"
	"html"
	"log/slog"
	"net/url"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode/utf8"
)

//go:embed shows.json
var showsJSON []byte

func DefaultShows() ([]Show, error) {
	var shows []Show
	if err := json.Unmarshal(showsJSON, &shows); err != nil {
		return nil, fmt.Errorf("parse shows.json: %w", err)
	}
	seen := map[string]bool{}
	for i, show := range shows {
		if show.ID == "" || show.Name == "" || seen[show.ID] {
			return nil, fmt.Errorf("shows.json entry %d: needs a unique id and a name", i)
		}
		seen[show.ID] = true
		if show.FeedURL != "" {
			if parsed, err := url.Parse(show.FeedURL); err != nil || parsed.Scheme != "https" {
				return nil, fmt.Errorf("shows.json entry %d: feed_url must be an https URL", i)
			}
		}
	}
	return shows, nil
}

type Service struct {
	shows    []Show
	rss      FeedReader
	youtube  PlaylistSource
	playlist PlaylistStore
	now      func() time.Time

	mu    sync.Mutex
	feeds map[string]feedEntry
}

type feedEntry struct {
	episodes  []Episode
	fetchedAt time.Time
	failedAt  time.Time
}

func NewService(shows []Show, rss FeedReader, youtube PlaylistSource, playlist PlaylistStore) *Service {
	return &Service{
		shows:    shows,
		rss:      rss,
		youtube:  youtube,
		playlist: playlist,
		now:      time.Now,
		feeds:    map[string]feedEntry{},
	}
}

func (service *Service) Shows(ctx context.Context) ([]Show, map[string]*Episode) {
	latest := map[string]*Episode{}
	for _, show := range service.shows {
		episodes := service.episodes(ctx, show)
		if len(episodes) > 0 {
			episode := episodes[0]
			latest[show.ID] = &episode
		}
	}
	return service.shows, latest
}

func (service *Service) Latest(ctx context.Context) *Episode {
	_, latest := service.Shows(ctx)
	var newest *Episode
	for _, episode := range latest {
		if newest == nil || episode.PublishedAt.After(newest.PublishedAt) {
			newest = episode
		}
	}
	return newest
}

func (service *Service) Episodes(ctx context.Context, showID string, limit int) (Show, []Episode, error) {
	for _, show := range service.shows {
		if show.ID != showID {
			continue
		}
		if limit <= 0 || limit > MaxEpisodes {
			limit = MaxEpisodes
		}
		episodes := service.episodes(ctx, show)
		if len(episodes) > limit {
			episodes = episodes[:limit]
		}
		return show, episodes, nil
	}
	return Show{}, nil, ErrUnknownShow
}

func (service *Service) episodes(ctx context.Context, show Show) []Episode {
	if show.FeedURL == "" && show.PlaylistID == "" {
		return nil
	}
	service.mu.Lock()
	defer service.mu.Unlock()
	now := service.now()
	entry := service.feeds[show.ID]
	fresh := !entry.fetchedAt.IsZero() && now.Sub(entry.fetchedAt) < feedTTL
	backingOff := !entry.failedAt.IsZero() && now.Sub(entry.failedAt) < retryAfter
	if fresh || backingOff {
		return entry.episodes
	}
	episodes, err := service.read(ctx, show, now)
	sort.SliceStable(episodes, func(i, j int) bool { return episodes[i].PublishedAt.After(episodes[j].PublishedAt) })
	if err != nil {
		slog.Error("Read podcast feed", "show", show.ID, "error", err)
		entry.failedAt = now
		if len(episodes) > 0 {
			entry.episodes = episodes
		}
		service.feeds[show.ID] = entry
		return entry.episodes
	}
	service.feeds[show.ID] = feedEntry{episodes: episodes, fetchedAt: now}
	return episodes
}

func (service *Service) read(ctx context.Context, show Show, now time.Time) ([]Episode, error) {
	if show.PlaylistID == "" {
		return service.rss.Episodes(ctx, show)
	}
	return service.playlistEpisodes(ctx, show, now)
}

func (service *Service) playlistEpisodes(ctx context.Context, show Show, now time.Time) ([]Episode, error) {
	syncErr := service.syncPlaylistIfStale(ctx, show.PlaylistID, now)
	if errors.Is(syncErr, ErrYouTubeDisabled) {
		syncErr = nil
	}
	videos, err := service.playlist.PlaylistVideos(ctx, show.PlaylistID, maxPlaylistEpisodes)
	if err != nil {
		return nil, errors.Join(syncErr, err)
	}
	return playlistEpisodes(show.ID, videos), syncErr
}

func (service *Service) syncPlaylistIfStale(ctx context.Context, playlistID string, now time.Time) error {
	syncedAt, err := service.playlist.PlaylistSyncedAt(ctx, playlistID)
	if err != nil {
		return err
	}
	if !syncedAt.IsZero() && now.Sub(syncedAt) < feedTTL {
		return nil
	}
	return service.syncPlaylist(ctx, playlistID, now)
}

func (service *Service) syncPlaylist(ctx context.Context, playlistID string, now time.Time) error {
	ids, err := service.youtube.PlaylistVideoIDs(ctx, playlistID)
	if err != nil {
		return err
	}
	settled, err := service.playlist.SettledVideoIDs(ctx, ids)
	if err != nil {
		return err
	}
	unsettled := unsettledIDs(ids, settled)
	for start := 0; start < len(unsettled); start += youtubePageSize {
		end := min(start+youtubePageSize, len(unsettled))
		videos, err := service.youtube.Videos(ctx, unsettled[start:end])
		if err != nil {
			return err
		}
		if err := service.playlist.SaveVideos(ctx, videos, now); err != nil {
			return err
		}
	}
	return service.playlist.ReplacePlaylist(ctx, playlistID, ids, now)
}

func unsettledIDs(ids []string, settled map[string]bool) []string {
	unsettled := make([]string, 0, len(ids))
	for _, id := range ids {
		if !settled[id] {
			unsettled = append(unsettled, id)
		}
	}
	return unsettled
}

func playlistEpisodes(showID string, videos []YouTubeVideo) []Episode {
	episodes := make([]Episode, 0, len(videos))
	for _, video := range videos {
		if video.State != BroadcastNone || video.Duration < minEpisodeLength {
			continue
		}
		episodes = append(episodes, Episode{
			ID:          video.ID,
			ShowID:      showID,
			Title:       strings.TrimSpace(video.Title),
			Summary:     plainText(firstParagraph(video.Description), summaryRunes),
			PublishedAt: video.PublishedAt,
			Duration:    video.Duration,
			Link:        "https://www.youtube.com/watch?v=" + video.ID,
			Thumbnail:   video.LargeThumbnailURL,
		})
	}
	return episodes
}

func knownBroadcastState(value string) (BroadcastState, bool) {
	switch state := BroadcastState(value); state {
	case BroadcastNone, BroadcastLive, BroadcastUpcoming:
		return state, true
	default:
		return "", false
	}
}

func firstThumbnail(thumbnails map[string]string, sizes ...string) string {
	for _, size := range sizes {
		if thumb := thumbnails[size]; strings.HasPrefix(thumb, "https://") {
			return thumb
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

type rssFeed struct {
	Channel struct {
		Items []rssItem `xml:"item"`
	} `xml:"channel"`
}

type rssItem struct {
	Title       string `xml:"title"`
	Link        string `xml:"link"`
	GUID        string `xml:"guid"`
	PubDate     string `xml:"pubDate"`
	Description string `xml:"description"`
	Summary     string `xml:"http://www.itunes.com/dtds/podcast-1.0.dtd summary"`
	Duration    string `xml:"http://www.itunes.com/dtds/podcast-1.0.dtd duration"`
	Enclosure   struct {
		URL  string `xml:"url,attr"`
		Type string `xml:"type,attr"`
	} `xml:"enclosure"`
}

func parseRSS(body []byte, showID string) ([]Episode, error) {
	var feed rssFeed
	if err := xml.Unmarshal(body, &feed); err != nil {
		return nil, fmt.Errorf("parse feed: %w", err)
	}
	episodes := make([]Episode, 0, len(feed.Channel.Items))
	for _, item := range feed.Channel.Items {
		audio := strings.TrimSpace(item.Enclosure.URL)
		if audio == "" || !strings.HasPrefix(audio, "https://") {
			continue
		}
		id := strings.TrimSpace(item.GUID)
		if id == "" {
			id = audio
		}
		summary := item.Summary
		if strings.TrimSpace(summary) == "" {
			summary = item.Description
		}
		episodes = append(episodes, Episode{
			ID:          id,
			ShowID:      showID,
			Title:       strings.TrimSpace(item.Title),
			Summary:     plainText(summary, summaryRunes),
			PublishedAt: parsePubDate(item.PubDate),
			Duration:    parseItunesDuration(item.Duration),
			AudioURL:    audio,
			Link:        httpsOnly(item.Link),
		})
	}
	return episodes, nil
}

var tagPattern = regexp.MustCompile(`<[^>]*>`)

func plainText(value string, limit int) string {
	text := strings.Join(strings.Fields(html.UnescapeString(tagPattern.ReplaceAllString(value, " "))), " ")
	if utf8.RuneCountInString(text) <= limit {
		return text
	}
	runes := []rune(text)[:limit]
	cut := string(runes)
	if space := strings.LastIndex(cut, " "); space > limit/2 {
		cut = cut[:space]
	}
	return strings.TrimRight(cut, " ,.;:") + "…"
}

var pubDateLayouts = []string{time.RFC1123Z, time.RFC1123, "Mon, 2 Jan 2006 15:04:05 -0700", "Mon, 2 Jan 2006 15:04:05 MST", time.RFC3339}

func parsePubDate(value string) time.Time {
	value = strings.TrimSpace(value)
	for _, layout := range pubDateLayouts {
		if parsed, err := time.Parse(layout, value); err == nil {
			return parsed
		}
	}
	return time.Time{}
}

func parseItunesDuration(value string) time.Duration {
	value = strings.TrimSpace(value)
	if value == "" {
		return 0
	}
	parts := strings.Split(value, ":")
	if len(parts) > 3 {
		return 0
	}
	total := 0
	for _, part := range parts {
		n, err := strconv.Atoi(part)
		if err != nil || n < 0 {
			return 0
		}
		total = total*60 + n
	}
	return time.Duration(total) * time.Second
}

func httpsOnly(raw string) string {
	raw = strings.TrimSpace(raw)
	if strings.HasPrefix(raw, "https://") {
		return raw
	}
	return ""
}
