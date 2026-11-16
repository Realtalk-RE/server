package articles

import (
	"encoding/json"
	"strings"
	"testing"
	"time"
)

func TestBodyFromSections(t *testing.T) {
	output, err := parseRewriteOutput(`{"topic": "Rates", "headline": "h", "dek": "d", "sentiment": "", "sentiment_label": "",
		"sections": [
			{"heading": "", "paragraphs": ["What happened.", "  ", "More detail."]},
			{"heading": "What it means for landlords", "paragraphs": ["Why it matters."]},
			{"heading": "Empty section", "paragraphs": []}
		]}`)
	if err != nil {
		t.Fatal(err)
	}
	got := bodyFromSections(output.Sections)
	want := []Block{
		{Text: "What happened."},
		{Text: "More detail."},
		{Heading: "What it means for landlords"},
		{Text: "Why it matters."},
		{Heading: "Empty section"},
	}
	if len(got) != len(want) {
		t.Fatalf("got %d blocks, want %d: %+v", len(got), len(want), got)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("block %d = %+v, want %+v", i, got[i], want[i])
		}
	}
}

func TestBodyFromSectionsDropsHeadingOnlyAndCaps(t *testing.T) {
	if got := bodyFromSections([]outputSection{{Heading: "Only a head"}}); got != nil {
		t.Fatalf("heading-only body should be nil, got %+v", got)
	}
	long := strings.Repeat("a", maxBlockChars+50)
	var many []string
	for i := 0; i < maxBodyBlocks+5; i++ {
		many = append(many, long)
	}
	got := bodyFromSections([]outputSection{{Paragraphs: many}})
	if len(got) != maxBodyBlocks {
		t.Fatalf("got %d blocks, want cap %d", len(got), maxBodyBlocks)
	}
	if len([]rune(got[0].Text)) != maxBlockChars {
		t.Fatalf("block not clipped: %d chars", len([]rune(got[0].Text)))
	}
}

func TestBodyRoundTripAndReadMinutes(t *testing.T) {
	sections := []Section{{Layout: LayoutStack, Parts: []Block{{Heading: "Head"}, {Text: strings.Repeat("word ", 460)}}}}
	if got := decodeBody(encodeBody(sections)); len(got) != 1 || len(got[0].Parts) != 2 || got[0].Parts[0].Heading != "Head" {
		t.Fatalf("round trip lost blocks: %+v", got)
	}
	if string(encodeBody(nil)) != "[]" {
		t.Fatal("empty body should encode as []")
	}
	if decodeBody([]byte("not json")) != nil {
		t.Fatal("malformed body should decode as nil")
	}
	if got := readMinutes(Article{Headline: "h", Dek: "d", Body: sections}); got != 3 {
		t.Fatalf("readMinutes = %d, want 3", got)
	}
	if got := readMinutes(Article{Headline: "h"}); got != 1 {
		t.Fatalf("readMinutes floor = %d, want 1", got)
	}
	view, _ := json.Marshal(toArticleView(Article{Headline: "h"}, timeNowForTest()))
	if !strings.Contains(string(view), `"body":[]`) {
		t.Fatalf("view should send an empty body array: %s", view)
	}
}

func timeNowForTest() time.Time { return time.Now() }
