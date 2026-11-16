package articles

import (
	"strings"
	"testing"
)

func TestDecodeLegacyBlocksReadAsStackSections(t *testing.T) {
	got := decodeBody([]byte(`[{"heading":"Why"},{"text":"Because."}]`))
	if len(got) != 2 || got[0].Layout != LayoutStack || got[0].Parts[0].Heading != "Why" || got[1].Parts[0].Text != "Because." {
		t.Fatalf("legacy blocks decoded as %+v", got)
	}
}

func TestCleanEditKeepsOnlyValidSections(t *testing.T) {
	valid := []Section{
		{Layout: "", Parts: []Block{{Heading: "  Why  "}, {Text: "Because."}}},
		{Layout: LayoutImageLeft, Parts: []Block{{Image: &Image{URL: "https://cdn.example.test/a.jpg", Alt: "A house"}}, {Text: "Story beside it."}}},
		{Layout: LayoutTextRight, Parts: []Block{{Text: "One."}, {Text: "Two."}}},
		{Layout: LayoutStack, Parts: []Block{{Text: "   "}}},
	}
	clean, err := CleanEdit(ArticleEdit{Topic: "Rates", Headline: "Headline", Dek: "Dek.", Body: valid})
	if err != nil {
		t.Fatal(err)
	}
	if len(clean.Body) != 3 || clean.Body[0].Layout != LayoutStack || clean.Body[0].Parts[0].Heading != "Why" {
		t.Fatalf("clean body = %+v", clean.Body)
	}
}

func TestCleanEditRejectsBadSections(t *testing.T) {
	base := ArticleEdit{Topic: "Rates", Headline: "Headline", Dek: "Dek."}
	cases := map[string][]Section{
		"unknown layout":          {{Layout: "float", Parts: []Block{{Text: "x"}}}},
		"image without alt":       {{Layout: LayoutStack, Parts: []Block{{Image: &Image{URL: "https://cdn.example.test/a.jpg"}}}}},
		"plain http image":        {{Layout: LayoutStack, Parts: []Block{{Image: &Image{URL: "http://cdn.example.test/a.jpg", Alt: "a"}}}}},
		"image beside two texts":  {{Layout: LayoutImageLeft, Parts: []Block{{Text: "a"}, {Text: "b"}}}},
		"text-right with picture": {{Layout: LayoutTextRight, Parts: []Block{{Text: "a"}, {Image: &Image{URL: "https://cdn.example.test/a.jpg", Alt: "a"}}}}},
		"heading and picture":     {{Layout: LayoutStack, Parts: []Block{{Heading: "h", Image: &Image{URL: "https://cdn.example.test/a.jpg", Alt: "a"}}}}},
		"long caption":            {{Layout: LayoutStack, Parts: []Block{{Image: &Image{URL: "https://cdn.example.test/a.jpg", Alt: "a", Caption: strings.Repeat("c", maxCaptionRunes+1)}}}}},
	}
	for name, body := range cases {
		edit := base
		edit.Body = body
		if _, err := CleanEdit(edit); err == nil {
			t.Fatalf("%s: expected an error", name)
		}
	}
}
