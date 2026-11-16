package articles

import (
	"context"
	"testing"
	"time"
)

func TestCitationNamesOutletTitleDateAndLink(t *testing.T) {
	item := FeedItem{
		SourceURL:    "https://www.bisnow.com/national/news/data-center/blackstone-aws",
		SourceOutlet: "Bisnow",
		Title:        "Blackstone's Data Center REIT Makes First Investment",
		PublishedAt:  time.Date(2026, 11, 16, 14, 0, 0, 0, time.UTC),
	}
	want := `Bisnow, "Blackstone's Data Center REIT Makes First Investment", Nov 16, 2026. https://www.bisnow.com/national/news/data-center/blackstone-aws`
	if got := Citation(item); got != want {
		t.Fatalf("citation\n got: %s\nwant: %s", got, want)
	}
}

func TestCitationWithoutOutletOrDateStillLinksTheSource(t *testing.T) {
	got := Citation(FeedItem{SourceURL: "https://example.test/a", Title: "Rents rise"})
	want := `Original report, "Rents rise". https://example.test/a`
	if got != want {
		t.Fatalf("citation\n got: %s\nwant: %s", got, want)
	}
}

func TestWithCitationAppendsSourcesSectionAfterTheStory(t *testing.T) {
	body := []Block{{Text: "Story."}}
	cited := WithCitation(body, FeedItem{SourceURL: "https://example.test/a", SourceOutlet: "Example", Title: "T"})
	if len(cited) != 3 || cited[1].Heading != CitationHeading || cited[2].Text == "" {
		t.Fatalf("expected story then a Sources heading and citation, got %+v", cited)
	}
	if len(body) != 1 {
		t.Fatal("WithCitation must not change the body it was given")
	}
}

func TestWithCitationSkipsItemsWithoutALink(t *testing.T) {
	body := []Block{{Text: "Story."}}
	if cited := WithCitation(body, FeedItem{Title: "T"}); len(cited) != 1 {
		t.Fatalf("expected no citation without a source link, got %+v", cited)
	}
}

func TestIngestedArticlesEndWithTheirCitation(t *testing.T) {
	fetcher := &fakeFetcher{itemsByFeed: map[string][]FeedItem{
		"https://feed.test/a": {{SourceURL: "https://example.test/new", Title: "New item about Phoenix rents", SourceOutlet: "Example"}},
	}}
	store := &fakeStore{existing: map[string]bool{}}

	NewArticleService(fetcher, &fakeRewriter{}, store).Ingest(context.Background(), FeedSources("https://feed.test/a"))

	if len(store.inserted) != 1 {
		t.Fatalf("expected 1 insert, got %d", len(store.inserted))
	}
	body := flattenParts(store.inserted[0].Body)
	if len(body) < 2 || body[len(body)-2].Heading != CitationHeading {
		t.Fatalf("expected the body to end with a Sources section, got %+v", body)
	}
	if want := `Example, "New item about Phoenix rents". https://example.test/new`; body[len(body)-1].Text != want {
		t.Fatalf("unexpected citation %q", body[len(body)-1].Text)
	}
}

func flattenParts(sections []Section) []Block {
	var blocks []Block
	for _, section := range sections {
		blocks = append(blocks, section.Parts...)
	}
	return blocks
}
