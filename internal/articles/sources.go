package articles

import (
	_ "embed"
	"encoding/json"
	"fmt"
	"strings"
)

// SourceKind says which fetcher reads a Source.
const (
	SourceKindFeed  = "feed"   // an RSS or Atom feed URL
	SourceKindXList = "x_list" // an X (Twitter) list ID, read through the X API
)

// Source is one place the worker pulls news from.
type Source struct {
	Name string `json:"name"`
	Kind string `json:"kind"`
	// URL is the feed URL for a feed, or the numeric list ID for an X list.
	URL string `json:"url"`
	// Broad marks a source that isn't only real estate (a general news search,
	// an X list). Its items must mention a real estate term to be kept; a trade
	// outlet's items are all kept.
	Broad bool `json:"broad"`
}

//go:embed sources.json
var defaultSourcesJSON []byte

// DefaultSources is the checked-in source list (sources.json). Adding a
// source is a one-entry edit there.
func DefaultSources() ([]Source, error) {
	var sources []Source
	if err := json.Unmarshal(defaultSourcesJSON, &sources); err != nil {
		return nil, fmt.Errorf("parse sources.json: %w", err)
	}
	for i, source := range sources {
		if source.Kind != SourceKindFeed && source.Kind != SourceKindXList {
			return nil, fmt.Errorf("sources.json entry %d: unknown kind %q", i, source.Kind)
		}
		if strings.TrimSpace(source.URL) == "" {
			return nil, fmt.Errorf("sources.json entry %d: url is required", i)
		}
	}
	return sources, nil
}

// FeedSources wraps plain feed URLs (e.g. from ARTICLE_FEED_URLS) as sources.
func FeedSources(urls ...string) []Source {
	sources := make([]Source, 0, len(urls))
	for _, u := range urls {
		sources = append(sources, Source{Name: u, Kind: SourceKindFeed, URL: u})
	}
	return sources
}
