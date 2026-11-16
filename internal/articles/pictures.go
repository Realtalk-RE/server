package articles

import (
	"context"
	"fmt"
	"html"
	"io"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"time"

	"github.com/google/uuid"
)

const (
	pageImageTimeout = 10 * time.Second
	maxPageBytes     = 512 << 10
	ogImageProperty  = "og:image"
)

var (
	metaTagPattern  = regexp.MustCompile(`(?i)<meta\s[^>]*>`)
	metaAttrPattern = regexp.MustCompile(`(?i)([a-z:_-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')`)
)

type ImageMirror interface {
	Mirror(ctx context.Context, articleID uuid.UUID, sourceURL string) (string, error)
}

type PageImageFinder interface {
	PageImage(ctx context.Context, pageURL string) (string, error)
}

type OGImageFinder struct {
	client *http.Client
}

func NewOGImageFinder(transport http.RoundTripper) *OGImageFinder {
	if transport == nil {
		transport = http.DefaultTransport
	}
	return &OGImageFinder{client: &http.Client{Transport: transport, Timeout: pageImageTimeout}}
}

func (finder *OGImageFinder) PageImage(ctx context.Context, pageURL string) (string, error) {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, pageURL, nil)
	if err != nil {
		return "", fmt.Errorf("build page request: %w", err)
	}
	request.Header.Set("User-Agent", userAgent)
	request.Header.Set("Accept", "text/html")

	response, err := finder.client.Do(request)
	if err != nil {
		return "", fmt.Errorf("fetch page %q: %w", pageURL, err)
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return "", fmt.Errorf("fetch page %q: status %d", pageURL, response.StatusCode)
	}

	page, err := io.ReadAll(io.LimitReader(response.Body, maxPageBytes))
	if err != nil {
		return "", fmt.Errorf("read page %q: %w", pageURL, err)
	}
	base := response.Request.URL
	return ogImageFromHTML(string(page), base), nil
}

func ogImageFromHTML(page string, base *url.URL) string {
	for _, tag := range metaTagPattern.FindAllString(page, -1) {
		attrs := map[string]string{}
		for _, match := range metaAttrPattern.FindAllStringSubmatch(tag, -1) {
			attrs[strings.ToLower(match[1])] = html.UnescapeString(match[2] + match[3])
		}
		if !strings.EqualFold(attrs["property"], ogImageProperty) && !strings.EqualFold(attrs["name"], ogImageProperty) {
			continue
		}
		content := strings.TrimSpace(attrs["content"])
		if content == "" {
			continue
		}
		reference, err := url.Parse(content)
		if err != nil {
			continue
		}
		return base.ResolveReference(reference).String()
	}
	return ""
}
