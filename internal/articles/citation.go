package articles

import (
	"fmt"
	"strings"
)

const (
	CitationHeading       = "Sources"
	maxCitedTitleRunes    = 300
	citationDateFormat    = "Jan 2, 2006"
	unknownOutletCitation = "Original report"
)

func WithCitation(body []Block, item FeedItem) []Block {
	if strings.TrimSpace(item.SourceURL) == "" {
		return body
	}
	cited := make([]Block, 0, len(body)+2)
	cited = append(cited, body...)
	return append(cited, Block{Heading: CitationHeading}, Block{Text: Citation(item)})
}

func Citation(item FeedItem) string {
	outlet := strings.TrimSpace(item.SourceOutlet)
	if outlet == "" {
		outlet = unknownOutletCitation
	}
	parts := []string{outlet}
	if title := clip(strings.Join(strings.Fields(item.Title), " "), maxCitedTitleRunes); title != "" {
		parts = append(parts, fmt.Sprintf("%q", title))
	}
	if !item.PublishedAt.IsZero() {
		parts = append(parts, item.PublishedAt.UTC().Format(citationDateFormat))
	}
	return strings.Join(parts, ", ") + ". " + strings.TrimSpace(item.SourceURL)
}
