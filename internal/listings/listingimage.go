package listings

import (
	"context"
	"errors"
	"html"
	"io"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"time"
)

const (
	listingPageMaxBytes   = 1 << 20
	listingPageTimeout    = 6 * time.Second
	listingPageMaxRedirs  = 3
	listingPageUserAgent  = "Mozilla/5.0 (compatible; RealTalkBot/1.0; +https://realtalk.app)"
	listingImageMaxLength = 2048
)

var listingPageHosts = []string{"zillow.com", "realtor.com", "redfin.com"}

var listingImageHosts = []string{"zillowstatic.com", "rdcpix.com", "ssl.cdn-redfin.com"}

var (
	metaTagPattern     = regexp.MustCompile(`(?is)<meta\s[^>]*>`)
	metaAttrPattern    = regexp.MustCompile(`(?is)([a-z:_-]+)\s*=\s*("([^"]*)"|'([^']*)')`)
	errImageNotOffered = errors.New("the listing page offers no photo")
)

type ImageFinder interface {
	FindImage(ctx context.Context, listingURL string) (string, error)
}

type PhotoMirror interface {
	MirrorListingPhoto(ctx context.Context, sourceURL string) (string, error)
}

type PageImageFinder struct {
	client *http.Client
}

func NewPageImageFinder() *PageImageFinder {
	return &PageImageFinder{client: &http.Client{
		Timeout: listingPageTimeout,
		CheckRedirect: func(req *http.Request, via []*http.Request) error {
			if len(via) >= listingPageMaxRedirs || !hostIn(req.URL.Hostname(), listingPageHosts) || req.URL.Scheme != "https" {
				return http.ErrUseLastResponse
			}
			return nil
		},
	}}
}

func (finder *PageImageFinder) FindImage(ctx context.Context, listingURL string) (string, error) {
	parsed, err := url.Parse(listingURL)
	if err != nil || parsed.Scheme != "https" || !hostIn(parsed.Hostname(), listingPageHosts) {
		return "", errImageNotOffered
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, parsed.String(), nil)
	if err != nil {
		return "", err
	}
	req.Header.Set("User-Agent", listingPageUserAgent)
	req.Header.Set("Accept", "text/html")
	resp, err := finder.client.Do(req)
	if err != nil {
		return "", err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return "", errImageNotOffered
	}
	page, err := io.ReadAll(io.LimitReader(resp.Body, listingPageMaxBytes))
	if err != nil {
		return "", err
	}
	image := socialImage(string(page))
	if checkImageURL(image) != nil {
		return "", errImageNotOffered
	}
	return image, nil
}

func socialImage(page string) string {
	for _, tag := range metaTagPattern.FindAllString(page, -1) {
		attrs := map[string]string{}
		for _, match := range metaAttrPattern.FindAllStringSubmatch(tag, -1) {
			attrs[strings.ToLower(match[1])] = html.UnescapeString(match[3] + match[4])
		}
		name := strings.ToLower(attrs["property"] + attrs["name"])
		if name == "og:image" || name == "og:image:secure_url" || name == "twitter:image" {
			return strings.TrimSpace(attrs["content"])
		}
	}
	return ""
}

func checkImageURL(raw string) error {
	if raw == "" {
		return nil
	}
	parsed, err := url.Parse(raw)
	if err != nil || len(raw) > listingImageMaxLength || parsed.Scheme != "https" || parsed.User != nil ||
		!hostIn(parsed.Hostname(), listingImageHosts) {
		return invalid("the photo must come from the Zillow, Realtor.com or Redfin listing")
	}
	return nil
}

func AllowImageHosts(hosts ...string) {
	for _, host := range hosts {
		if host != "" && !hostIn(host, listingImageHosts) {
			listingImageHosts = append(listingImageHosts, strings.ToLower(host))
		}
	}
}

func hostIn(host string, domains []string) bool {
	host = strings.ToLower(host)
	for _, domain := range domains {
		if host == domain || strings.HasSuffix(host, "."+domain) {
			return true
		}
	}
	return false
}
