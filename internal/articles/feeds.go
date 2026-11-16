package articles

import (
	"context"
	"encoding/xml"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"
)

// maxFeedBodyBytes bounds how much of a feed response we'll read. Real
// RSS/Atom feeds are small; this just stops a misbehaving or malicious
// source from exhausting memory.
const maxFeedBodyBytes = 5 << 20

// userAgent names the worker honestly, so a site can see who is reading its
// feed and block or allow it on purpose.
const userAgent = "RealTalkNewsBot/1.0 (+https://www.realtalkrealestate.com)"

// feedRequestTimeout bounds how long fetching a single feed is allowed to
// take, so one slow source can't stall an entire ingest run.
const feedRequestTimeout = 15 * time.Second

// dateLayouts are the timestamp formats this parser accepts, tried in
// order: RSS's pubDate is usually RFC1123Z, sometimes RFC1123; Atom's
// updated/published is RFC3339.
var dateLayouts = []string{
	time.RFC1123Z,
	time.RFC1123,
	time.RFC3339,
}

// RSSAtomFetcher reads RSS 2.0 and Atom feeds over plain HTTP(S) - "feeds
// from anywhere" per the source list, rather than bespoke per-site HTML
// scrapers that would be both fragile and more likely to run afoul of a
// specific site's terms of service. A published, syndication-intended feed
// is the lowest-friction, lowest-risk source format for this.
type RSSAtomFetcher struct {
	httpClient *http.Client
}

// NewRSSAtomFetcher returns a feed fetcher with a bounded request timeout.
func NewRSSAtomFetcher() *RSSAtomFetcher {
	return &RSSAtomFetcher{httpClient: &http.Client{Timeout: feedRequestTimeout}}
}

type rssFeed struct {
	Channel struct {
		Title string    `xml:"title"`
		Items []rssItem `xml:"item"`
	} `xml:"channel"`
}

type rssItem struct {
	Title           string     `xml:"title"`
	Link            string     `xml:"link"`
	Description     string     `xml:"description"`
	PubDate         string     `xml:"pubDate"`
	Source          string     `xml:"source"`
	Enclosures      []mediaRef `xml:"enclosure"`
	MediaContents   []mediaRef `xml:"http://search.yahoo.com/mrss/ content"`
	MediaThumbnails []mediaRef `xml:"http://search.yahoo.com/mrss/ thumbnail"`
}

type mediaRef struct {
	URL    string `xml:"url,attr"`
	Type   string `xml:"type,attr"`
	Medium string `xml:"medium,attr"`
}

type atomFeed struct {
	Title   string      `xml:"title"`
	Entries []atomEntry `xml:"entry"`
}

type atomEntry struct {
	Title           string     `xml:"title"`
	Links           []atomLink `xml:"link"`
	Summary         string     `xml:"summary"`
	Updated         string     `xml:"updated"`
	MediaThumbnails []mediaRef `xml:"http://search.yahoo.com/mrss/ thumbnail"`
}

type atomLink struct {
	Href string `xml:"href,attr"`
	Rel  string `xml:"rel,attr"`
	Type string `xml:"type,attr"`
}

// FetchItems fetches and parses feedURL, trying RSS 2.0 first and falling
// back to Atom. It returns every entry the feed currently lists; the caller
// (ArticleService.Ingest) is responsible for skipping ones already seen.
func (fetcher *RSSAtomFetcher) FetchItems(ctx context.Context, feedURL string) ([]FeedItem, error) {
	response, err := fetcher.getFeed(ctx, feedURL)
	if err != nil {
		return nil, err
	}
	defer response.Body.Close()
	if response.StatusCode >= 300 {
		return nil, fmt.Errorf("fetch feed %q: status %d", feedURL, response.StatusCode)
	}

	body, err := io.ReadAll(io.LimitReader(response.Body, maxFeedBodyBytes))
	if err != nil {
		return nil, fmt.Errorf("read feed %q: %w", feedURL, err)
	}

	defaultOutlet := outletFromURL(feedURL)

	var rss rssFeed
	if err := xml.Unmarshal(body, &rss); err == nil && len(rss.Channel.Items) > 0 {
		outlet := defaultOutlet
		if rss.Channel.Title != "" {
			outlet = rss.Channel.Title
		}
		return rssFeedItems(rss, outlet), nil
	}

	var atom atomFeed
	if err := xml.Unmarshal(body, &atom); err == nil && len(atom.Entries) > 0 {
		outlet := defaultOutlet
		if atom.Title != "" {
			outlet = atom.Title
		}
		return atomFeedItems(atom, outlet), nil
	}

	return nil, fmt.Errorf("feed %q is not a recognizable RSS or Atom feed", feedURL)
}

func rssFeedItems(feed rssFeed, outlet string) []FeedItem {
	items := make([]FeedItem, 0, len(feed.Channel.Items))
	for _, item := range feed.Channel.Items {
		link := strings.TrimSpace(item.Link)
		if link == "" {
			continue
		}
		itemOutlet := outlet
		title := strings.TrimSpace(item.Title)
		summary := strings.TrimSpace(item.Description)
		if source := strings.TrimSpace(item.Source); source != "" {
			itemOutlet = strings.TrimPrefix(source, "www.")
			title = strings.TrimSpace(strings.TrimSuffix(title, " - "+source))
			if strings.Contains(summary, "<a ") {
				summary = ""
			}
		}
		items = append(items, FeedItem{
			SourceURL:    link,
			SourceOutlet: itemOutlet,
			Title:        title,
			Summary:      summary,
			ImageURL:     rssPictureURL(item),
			PublishedAt:  parseFeedTime(item.PubDate),
		})
	}
	return items
}

func atomFeedItems(feed atomFeed, outlet string) []FeedItem {
	items := make([]FeedItem, 0, len(feed.Entries))
	for _, entry := range feed.Entries {
		link := atomAlternateLink(entry.Links)
		if link == "" {
			continue
		}
		items = append(items, FeedItem{
			SourceURL:    link,
			SourceOutlet: outlet,
			Title:        strings.TrimSpace(entry.Title),
			Summary:      strings.TrimSpace(entry.Summary),
			ImageURL:     atomPictureURL(entry),
			PublishedAt:  parseFeedTime(entry.Updated),
		})
	}
	return items
}

func rssPictureURL(item rssItem) string {
	for _, content := range item.MediaContents {
		if isImageMedia(content) {
			if link := strings.TrimSpace(content.URL); link != "" {
				return link
			}
		}
	}
	for _, thumbnail := range item.MediaThumbnails {
		if link := strings.TrimSpace(thumbnail.URL); link != "" {
			return link
		}
	}
	for _, enclosure := range item.Enclosures {
		if isImageType(enclosure.Type) {
			if link := strings.TrimSpace(enclosure.URL); link != "" {
				return link
			}
		}
	}
	return ""
}

func atomPictureURL(entry atomEntry) string {
	for _, link := range entry.Links {
		if strings.EqualFold(link.Rel, "enclosure") && isImageType(link.Type) {
			if href := strings.TrimSpace(link.Href); href != "" {
				return href
			}
		}
	}
	for _, thumbnail := range entry.MediaThumbnails {
		if link := strings.TrimSpace(thumbnail.URL); link != "" {
			return link
		}
	}
	return ""
}

func isImageMedia(media mediaRef) bool {
	return isImageType(media.Type) || strings.EqualFold(media.Medium, "image")
}

func isImageType(mediaType string) bool {
	return strings.HasPrefix(strings.ToLower(strings.TrimSpace(mediaType)), "image/")
}

// atomAlternateLink picks the entry's readable-page link: the one marked
// rel="alternate", or the first link at all if none is marked (many feeds
// omit rel on a single link, which implicitly means "alternate").
func atomAlternateLink(links []atomLink) string {
	for _, link := range links {
		if link.Rel == "alternate" {
			return link.Href
		}
	}
	for _, link := range links {
		if link.Rel == "" {
			return link.Href
		}
	}
	if len(links) > 0 {
		return links[0].Href
	}
	return ""
}

// parseFeedTime tries each accepted layout, falling back to now if the feed
// entry's date is missing or in a format this parser doesn't handle - a
// cosmetic degradation (the article sorts as "just now"), not a fatal one.
func parseFeedTime(value string) time.Time {
	value = strings.TrimSpace(value)
	for _, layout := range dateLayouts {
		if parsed, err := time.Parse(layout, value); err == nil {
			return parsed
		}
	}
	return time.Now().UTC()
}

// outletFromURL derives a fallback outlet name from feedURL's host when the
// feed itself doesn't supply a title.
func outletFromURL(feedURL string) string {
	parsed, err := url.Parse(feedURL)
	if err != nil || parsed.Host == "" {
		return "source"
	}
	return strings.TrimPrefix(parsed.Host, "www.")
}

const (
	defaultRateLimitWait = 5 * time.Second
	maxRateLimitWait     = 20 * time.Second
)

func (fetcher *RSSAtomFetcher) getFeed(ctx context.Context, feedURL string) (*http.Response, error) {
	response, err := fetcher.sendFeedRequest(ctx, feedURL)
	if err != nil {
		return nil, err
	}
	if response.StatusCode != http.StatusTooManyRequests {
		return response, nil
	}
	wait := rateLimitWait(response.Header.Get("Retry-After"))
	_ = response.Body.Close()
	slog.Warn("Feed rate limited; retrying once", "feed", feedURL, "wait", wait.String())
	timer := time.NewTimer(wait)
	defer timer.Stop()
	select {
	case <-ctx.Done():
		return nil, fmt.Errorf("fetch feed %q: %w", feedURL, ctx.Err())
	case <-timer.C:
	}
	return fetcher.sendFeedRequest(ctx, feedURL)
}

func (fetcher *RSSAtomFetcher) sendFeedRequest(ctx context.Context, feedURL string) (*http.Response, error) {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, feedURL, nil)
	if err != nil {
		return nil, fmt.Errorf("build feed request: %w", err)
	}
	request.Header.Set("User-Agent", userAgent)
	request.Header.Set("Accept", "application/rss+xml, application/atom+xml, application/xml;q=0.9, */*;q=0.5")
	response, err := fetcher.httpClient.Do(request)
	if err != nil {
		return nil, fmt.Errorf("fetch feed %q: %w", feedURL, err)
	}
	return response, nil
}

func rateLimitWait(retryAfter string) time.Duration {
	seconds, err := strconv.Atoi(strings.TrimSpace(retryAfter))
	if err != nil || seconds < 0 {
		return defaultRateLimitWait
	}
	wait := time.Duration(seconds) * time.Second
	if wait > maxRateLimitWait {
		return maxRateLimitWait
	}
	return wait
}
