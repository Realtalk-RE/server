package articles

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"time"
)

// xAPIBase is the X (Twitter) API v2. Reading list timelines needs a paid
// API tier; the bearer token comes from X_BEARER_TOKEN.
const xAPIBase = "https://api.x.com/2"

// XListFetcher reads the latest posts in an X list and keeps the ones that
// link to an article: the article is the news item, the post is how we found
// it. Posts with no outside link (opinions, replies, threads) are skipped —
// there's no source to credit or rewrite.
type XListFetcher struct {
	bearerToken string
	baseURL     string
	httpClient  *http.Client
}

// NewXListFetcher returns a fetcher that authenticates with bearerToken.
func NewXListFetcher(bearerToken string) *XListFetcher {
	return &XListFetcher{
		bearerToken: bearerToken,
		baseURL:     xAPIBase,
		httpClient:  &http.Client{Timeout: feedRequestTimeout},
	}
}

type xListResponse struct {
	Data []struct {
		ID        string `json:"id"`
		Text      string `json:"text"`
		CreatedAt string `json:"created_at"`
		Entities  struct {
			URLs []struct {
				ExpandedURL string `json:"expanded_url"`
				UnwoundURL  string `json:"unwound_url"`
				Title       string `json:"title"`
				Description string `json:"description"`
			} `json:"urls"`
		} `json:"entities"`
	} `json:"data"`
}

// FetchItems reads list listID (a numeric ID, as in x.com/i/lists/<id>).
func (fetcher *XListFetcher) FetchItems(ctx context.Context, listID string) ([]FeedItem, error) {
	endpoint := fmt.Sprintf("%s/lists/%s/tweets?%s", fetcher.baseURL, url.PathEscape(listID), url.Values{
		"max_results":  {"100"},
		"tweet.fields": {"created_at,entities"},
	}.Encode())
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return nil, fmt.Errorf("build X list request: %w", err)
	}
	request.Header.Set("Authorization", "Bearer "+fetcher.bearerToken)
	request.Header.Set("User-Agent", userAgent)

	response, err := fetcher.httpClient.Do(request)
	if err != nil {
		return nil, fmt.Errorf("fetch X list %q: %w", listID, err)
	}
	defer response.Body.Close()
	body, err := io.ReadAll(io.LimitReader(response.Body, maxFeedBodyBytes))
	if err != nil {
		return nil, fmt.Errorf("read X list %q: %w", listID, err)
	}
	if response.StatusCode >= 300 {
		return nil, fmt.Errorf("fetch X list %q: status %d: %s", listID, response.StatusCode, truncate(string(body), 200))
	}

	var parsed xListResponse
	if err := json.Unmarshal(body, &parsed); err != nil {
		return nil, fmt.Errorf("parse X list %q: %w", listID, err)
	}

	var items []FeedItem
	for _, post := range parsed.Data {
		for _, link := range post.Entities.URLs {
			target := link.UnwoundURL
			if target == "" {
				target = link.ExpandedURL
			}
			if !isArticleLink(target) {
				continue
			}
			title := strings.TrimSpace(link.Title)
			if title == "" {
				title = postText(post.Text)
			}
			summary := strings.TrimSpace(link.Description)
			if summary == "" {
				summary = postText(post.Text)
			}
			createdAt, _ := time.Parse(time.RFC3339, post.CreatedAt)
			items = append(items, FeedItem{
				SourceURL:    target,
				SourceOutlet: outletFromURL(target),
				Title:        title,
				Summary:      summary,
				PublishedAt:  createdAt,
			})
			break // one article per post
		}
	}
	return items, nil
}

// isArticleLink is true for an outside http(s) link — not a link back to X
// itself (quoted posts, photos) or a bare shortener we couldn't expand.
func isArticleLink(raw string) bool {
	parsed, err := url.Parse(raw)
	if err != nil || (parsed.Scheme != "http" && parsed.Scheme != "https") {
		return false
	}
	host := strings.TrimPrefix(strings.ToLower(parsed.Host), "www.")
	switch host {
	case "", "x.com", "twitter.com", "t.co", "mobile.twitter.com", "pic.twitter.com":
		return false
	}
	return true
}

var shortLinkPattern = regexp.MustCompile(`https?://\S+`)

// postText is a post's text without its t.co links.
func postText(text string) string {
	return strings.Join(strings.Fields(shortLinkPattern.ReplaceAllString(text, "")), " ")
}

func truncate(text string, limit int) string {
	if len(text) <= limit {
		return text
	}
	return text[:limit] + "…"
}
