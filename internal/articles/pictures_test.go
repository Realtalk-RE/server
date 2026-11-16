package articles

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"net/url"
	"testing"

	"github.com/google/uuid"
)

const mediaNamespace = `xmlns:media="http://search.yahoo.com/mrss/"`

func rssWithItem(itemXML string) string {
	return `<?xml version="1.0"?><rss version="2.0" ` + mediaNamespace + `><channel><title>Feed</title><item><title>Story</title><link>https://example.test/story</link><description>Summary.</description>` + itemXML + `</item></channel></rss>`
}

func atomWithEntry(entryXML string) string {
	return `<?xml version="1.0"?><feed xmlns="http://www.w3.org/2005/Atom" ` + mediaNamespace + `><title>Feed</title><entry><title>Story</title><link rel="alternate" href="https://example.test/story"/>` + entryXML + `<updated>2026-11-11T10:00:00Z</updated></entry></feed>`
}

func fetchPictureURL(t *testing.T, body string) string {
	t.Helper()
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write([]byte(body))
	}))
	defer server.Close()
	items, err := NewRSSAtomFetcher().FetchItems(context.Background(), server.URL)
	if err != nil {
		t.Fatal(err)
	}
	if len(items) != 1 {
		t.Fatalf("expected 1 item, got %d", len(items))
	}
	return items[0].ImageURL
}

func TestRSSPictureFromMediaContentWithImageType(t *testing.T) {
	got := fetchPictureURL(t, rssWithItem(`<media:content url="https://img.test/content.jpg" type="image/jpeg"/>`))
	if got != "https://img.test/content.jpg" {
		t.Fatalf("ImageURL = %q", got)
	}
}

func TestRSSPictureFromMediaContentWithImageMedium(t *testing.T) {
	got := fetchPictureURL(t, rssWithItem(`<media:content url="https://img.test/medium.png" medium="image"/>`))
	if got != "https://img.test/medium.png" {
		t.Fatalf("ImageURL = %q", got)
	}
}

func TestRSSPictureIgnoresMediaContentThatIsNotAnImage(t *testing.T) {
	got := fetchPictureURL(t, rssWithItem(`<media:content url="https://video.test/clip.mp4" type="video/mp4"/>`))
	if got != "" {
		t.Fatalf("ImageURL = %q, want empty", got)
	}
}

func TestRSSPictureFromMediaThumbnail(t *testing.T) {
	got := fetchPictureURL(t, rssWithItem(`<media:thumbnail url="https://img.test/thumb.jpg"/>`))
	if got != "https://img.test/thumb.jpg" {
		t.Fatalf("ImageURL = %q", got)
	}
}

func TestRSSPictureFromImageEnclosure(t *testing.T) {
	got := fetchPictureURL(t, rssWithItem(`<enclosure url="https://img.test/enclosure.webp" type="image/webp" length="1200"/>`))
	if got != "https://img.test/enclosure.webp" {
		t.Fatalf("ImageURL = %q", got)
	}
}

func TestRSSPictureIgnoresEnclosureThatIsNotAnImage(t *testing.T) {
	got := fetchPictureURL(t, rssWithItem(`<enclosure url="https://audio.test/story.mp3" type="audio/mpeg"/>`))
	if got != "" {
		t.Fatalf("ImageURL = %q, want empty", got)
	}
}

func TestRSSPicturePrefersMediaContentOverThumbnailAndEnclosure(t *testing.T) {
	got := fetchPictureURL(t, rssWithItem(
		`<enclosure url="https://img.test/enclosure.jpg" type="image/jpeg"/>`+
			`<media:thumbnail url="https://img.test/thumb.jpg"/>`+
			`<media:content url="https://img.test/content.jpg" type="image/jpeg"/>`))
	if got != "https://img.test/content.jpg" {
		t.Fatalf("ImageURL = %q, want the media:content picture", got)
	}
}

func TestRSSPicturePrefersThumbnailOverImageEnclosure(t *testing.T) {
	got := fetchPictureURL(t, rssWithItem(
		`<enclosure url="https://img.test/enclosure.jpg" type="image/jpeg"/>`+
			`<media:thumbnail url="https://img.test/thumb.jpg"/>`))
	if got != "https://img.test/thumb.jpg" {
		t.Fatalf("ImageURL = %q, want the media:thumbnail picture", got)
	}
}

func TestAtomPictureFromImageEnclosureLink(t *testing.T) {
	got := fetchPictureURL(t, atomWithEntry(`<link rel="enclosure" type="image/png" href="https://img.test/atom.png"/>`))
	if got != "https://img.test/atom.png" {
		t.Fatalf("ImageURL = %q", got)
	}
}

func TestAtomPictureIgnoresEnclosureLinkThatIsNotAnImage(t *testing.T) {
	got := fetchPictureURL(t, atomWithEntry(`<link rel="enclosure" type="audio/mpeg" href="https://audio.test/a.mp3"/>`))
	if got != "" {
		t.Fatalf("ImageURL = %q, want empty", got)
	}
}

func TestAtomPictureFromMediaThumbnail(t *testing.T) {
	got := fetchPictureURL(t, atomWithEntry(`<media:thumbnail url="https://img.test/atom-thumb.jpg"/>`))
	if got != "https://img.test/atom-thumb.jpg" {
		t.Fatalf("ImageURL = %q", got)
	}
}

func TestAtomPicturePrefersImageEnclosureOverThumbnail(t *testing.T) {
	got := fetchPictureURL(t, atomWithEntry(
		`<media:thumbnail url="https://img.test/atom-thumb.jpg"/>`+
			`<link rel="enclosure" type="image/jpeg" href="https://img.test/atom-enclosure.jpg"/>`))
	if got != "https://img.test/atom-enclosure.jpg" {
		t.Fatalf("ImageURL = %q, want the enclosure picture", got)
	}
}

func TestOGImageFromHTMLResolvesRelativeLinks(t *testing.T) {
	base, _ := url.Parse("https://news.test/articles/rates")
	page := `<html><head><meta property="og:title" content="Rates"><meta property="og:image" content="/images/rates.jpg?w=1&amp;h=2"></head></html>`
	if got := ogImageFromHTML(page, base); got != "https://news.test/images/rates.jpg?w=1&h=2" {
		t.Fatalf("ogImageFromHTML = %q", got)
	}
}

func TestOGImageFromHTMLAcceptsNameAndSingleQuotes(t *testing.T) {
	base, _ := url.Parse("https://news.test/a")
	page := `<meta name='og:image' content='https://cdn.test/one.jpg'>`
	if got := ogImageFromHTML(page, base); got != "https://cdn.test/one.jpg" {
		t.Fatalf("ogImageFromHTML = %q", got)
	}
}

func TestOGImageFromHTMLIsEmptyWithoutOGImage(t *testing.T) {
	base, _ := url.Parse("https://news.test/a")
	page := `<meta property="og:title" content="Only a title"><meta property="og:image" content="">`
	if got := ogImageFromHTML(page, base); got != "" {
		t.Fatalf("ogImageFromHTML = %q, want empty", got)
	}
}

func TestOGImageFinderReadsSourcePage(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(`<head><meta property="og:image" content="https://img.test/page.jpg"></head>`))
	}))
	defer server.Close()

	got, err := NewOGImageFinder(nil).PageImage(context.Background(), server.URL+"/story")
	if err != nil {
		t.Fatal(err)
	}
	if got != "https://img.test/page.jpg" {
		t.Fatalf("PageImage = %q", got)
	}
}

func TestOGImageFinderReportsFailedPage(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		http.Error(w, "gone", http.StatusNotFound)
	}))
	defer server.Close()

	if _, err := NewOGImageFinder(nil).PageImage(context.Background(), server.URL+"/story"); err == nil {
		t.Fatal("expected an error for a 404 page")
	}
}

type fakeImageMirror struct {
	requested []string
	err       error
}

func (fake *fakeImageMirror) Mirror(_ context.Context, articleID uuid.UUID, sourceURL string) (string, error) {
	fake.requested = append(fake.requested, sourceURL)
	if fake.err != nil {
		return "", fake.err
	}
	return "https://cdn.test/articles/" + articleID.String() + "/stored.jpg", nil
}

type fakePageImages struct {
	image     string
	err       error
	requested []string
}

func (fake *fakePageImages) PageImage(_ context.Context, pageURL string) (string, error) {
	fake.requested = append(fake.requested, pageURL)
	return fake.image, fake.err
}

func ingestOne(t *testing.T, item FeedItem, mirror ImageMirror, pages PageImageFinder) Article {
	t.Helper()
	fetcher := &fakeFetcher{itemsByFeed: map[string][]FeedItem{"https://feed.test/a": {item}}}
	store := &fakeStore{existing: map[string]bool{}}
	service := NewArticleService(fetcher, &fakeRewriter{}, store)
	service.Images = mirror
	service.PageImages = pages
	service.Ingest(context.Background(), FeedSources("https://feed.test/a"))
	if len(store.inserted) != 1 {
		t.Fatalf("expected 1 insert, got %d", len(store.inserted))
	}
	return store.inserted[0]
}

func TestIngestPutsStoryPictureFirstWithItsTitleAsAlt(t *testing.T) {
	mirror := &fakeImageMirror{}
	item := FeedItem{SourceURL: "https://example.test/new", Title: "Phoenix apartment rents climb again this year", SourceOutlet: "Example", ImageURL: "https://img.test/feed.jpg"}
	article := ingestOne(t, item, mirror, nil)

	if len(mirror.requested) != 1 || mirror.requested[0] != "https://img.test/feed.jpg" {
		t.Fatalf("mirror requested %v", mirror.requested)
	}
	if len(article.Body) < 2 {
		t.Fatalf("body has %d sections, want picture then text", len(article.Body))
	}
	picture := article.Body[0]
	if picture.Layout != LayoutStack || len(picture.Parts) != 1 || picture.Parts[0].Image == nil {
		t.Fatalf("first section = %+v, want a stack section with one picture", picture)
	}
	image := picture.Parts[0].Image
	if image.URL != "https://cdn.test/articles/"+article.ID.String()+"/stored.jpg" || image.Alt != "Phoenix apartment rents climb again this year" {
		t.Fatalf("picture = %+v", image)
	}
	last := article.Body[len(article.Body)-1]
	if len(last.Parts) != 2 || last.Parts[0].Heading != CitationHeading || last.Parts[1].Text == "" {
		t.Fatalf("citation section changed: %+v", last)
	}
}

func TestIngestFindsPictureOnSourcePageWhenFeedHasNone(t *testing.T) {
	mirror := &fakeImageMirror{}
	pages := &fakePageImages{image: "https://img.test/og.jpg"}
	item := FeedItem{SourceURL: "https://example.test/og", Title: "Landlords face a rent story without a feed picture"}
	article := ingestOne(t, item, mirror, pages)

	if len(pages.requested) != 1 || pages.requested[0] != "https://example.test/og" {
		t.Fatalf("page lookups = %v", pages.requested)
	}
	if len(mirror.requested) != 1 || mirror.requested[0] != "https://img.test/og.jpg" {
		t.Fatalf("mirror requested %v", mirror.requested)
	}
	if article.Body[0].Parts[0].Image == nil {
		t.Fatalf("expected a picture section, got %+v", article.Body[0])
	}
}

func TestIngestSkipsPageLookupWhenFeedHasPicture(t *testing.T) {
	pages := &fakePageImages{image: "https://img.test/og.jpg"}
	item := FeedItem{SourceURL: "https://example.test/feed", Title: "Landlords face a rent story with a feed picture", ImageURL: "https://img.test/feed.jpg"}
	ingestOne(t, item, &fakeImageMirror{}, pages)

	if len(pages.requested) != 0 {
		t.Fatalf("page lookups = %v, want none", pages.requested)
	}
}

func TestIngestStillStoresStoryWhenPictureFails(t *testing.T) {
	mirror := &fakeImageMirror{err: errors.New("picture too large")}
	item := FeedItem{SourceURL: "https://example.test/big", Title: "Big picture landlords rent story", ImageURL: "https://img.test/huge.jpg"}
	article := ingestOne(t, item, mirror, nil)

	if article.Status != StatusPendingReview {
		t.Fatalf("status = %q", article.Status)
	}
	for _, section := range article.Body {
		for _, part := range section.Parts {
			if part.Image != nil {
				t.Fatalf("expected no picture after a failed copy, got %+v", part.Image)
			}
		}
	}
}

func TestIngestLeavesPictureOutWhenNoStorageIsConfigured(t *testing.T) {
	pages := &fakePageImages{image: "https://img.test/og.jpg"}
	item := FeedItem{SourceURL: "https://example.test/nostore", Title: "Landlords face a rent story with no storage", ImageURL: "https://img.test/feed.jpg"}
	article := ingestOne(t, item, nil, pages)

	if len(pages.requested) != 0 {
		t.Fatalf("page lookups = %v, want none without storage", pages.requested)
	}
	if article.Body[0].Parts[0].Image != nil {
		t.Fatalf("expected no picture, got %+v", article.Body[0])
	}
}
