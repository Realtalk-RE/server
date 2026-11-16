// Package podcasts serves RealTalk's podcast shows and their episodes. The
// shows (name, note, cover tone and icon) are the checked-in shows.json;
// episodes are read from each show's RSS feed - the feed every podcast host
// publishes - so a new episode appears here as soon as it is published.
package podcasts

import (
	"context"
	_ "embed"
	"encoding/json"
	"encoding/xml"
	"errors"
	"fmt"
	"html"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode/utf8"
)

// Show is one podcast. FeedURL is its RSS feed; "" until the show has one,
// in which case it is listed with no episodes.
type Show struct {
	ID         string `json:"id"`
	Name       string `json:"name"`
	Note       string `json:"note"`
	Tone       string `json:"tone"`
	Icon       string `json:"icon"`
	FeedURL    string `json:"feed_url"`
	PlaylistID string `json:"playlist_id"`
}

// Episode is one episode from a show's feed.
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

//go:embed shows.json
var showsJSON []byte

// DefaultShows is the checked-in show list. Adding a show, or its feed, is
// a one-entry edit in shows.json.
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

// FeedReader downloads and parses one RSS feed.
type FeedReader interface {
	Episodes(ctx context.Context, show Show) ([]Episode, error)
}

const (
	feedTTL      = time.Hour
	retryAfter   = 10 * time.Minute
	maxFeedBytes = 16 << 20
	summaryRunes = 300
	// MaxEpisodes bounds one show's episode list.
	MaxEpisodes = maxPlaylistEpisodes
)

// ErrUnknownShow is a show id outside the show list.
var ErrUnknownShow = errors.New("unknown show")

// Service answers from an in-memory copy of each feed, refreshed at most
// once per feedTTL however many visitors ask.
type Service struct {
	shows  []Show
	reader FeedReader
	now    func() time.Time

	mu    sync.Mutex
	feeds map[string]feedEntry
}

type feedEntry struct {
	episodes  []Episode
	fetchedAt time.Time
	failedAt  time.Time
}

// NewService returns a service over shows, reading feeds with reader.
func NewService(shows []Show, reader FeedReader) *Service {
	return &Service{shows: shows, reader: reader, now: time.Now, feeds: map[string]feedEntry{}}
}

// Shows returns every show with its newest episode (nil when it has none).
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

// Latest is the newest episode across every show, or nil.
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

// Episodes returns one show's episodes, newest first.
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
	episodes, err := service.reader.Episodes(ctx, show)
	if err != nil {
		entry.failedAt = now
		service.feeds[show.ID] = entry
		slog.Error("Read podcast feed", "show", show.ID, "error", err)
		return entry.episodes
	}
	sort.SliceStable(episodes, func(i, j int) bool { return episodes[i].PublishedAt.After(episodes[j].PublishedAt) })
	service.feeds[show.ID] = feedEntry{episodes: episodes, fetchedAt: now}
	return episodes
}

// R S S ------------------------------------------- //

// RSSReader downloads feeds over HTTP.
type RSSReader struct{ httpClient *http.Client }

// NewRSSReader returns a reader with a sane timeout.
func NewRSSReader() *RSSReader {
	return &RSSReader{httpClient: &http.Client{Timeout: 20 * time.Second}}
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

// Episodes downloads show's feed.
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
		return nil, fmt.Errorf("download feed: status %d", response.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(response.Body, maxFeedBytes))
	if err != nil {
		return nil, fmt.Errorf("read feed: %w", err)
	}
	return parseRSS(body, show.ID)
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
			continue // not an episode we can play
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

// plainText strips HTML tags and entities, collapses whitespace, and cuts
// at limit runes on a word boundary.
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

// parseItunesDuration reads "2292", "38:12" or "1:02:05".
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
