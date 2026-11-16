package articles

import (
	"errors"
	"regexp"
	"strings"
)

// ErrUngroundedNumber means the rewrite's headline or dek states a number
// the source never did.
var ErrUngroundedNumber = errors.New("rewrite states a number the source doesn't")

// numberToken finds numbers as written: "6.75", "1,200", "2026", "$450k".
var numberToken = regexp.MustCompile(`\d[\d,]*(?:\.\d+)?`)

// numbersIn returns the numbers in text, normalized ("1,200" → "1200").
func numbersIn(text string) []string {
	matches := numberToken.FindAllString(text, -1)
	numbers := make([]string, 0, len(matches))
	for _, match := range matches {
		numbers = append(numbers, strings.ReplaceAll(match, ",", ""))
	}
	return numbers
}

// grounded reports whether every number in text appears in the source.
func grounded(text string, source map[string]bool) bool {
	for _, number := range numbersIn(text) {
		if !source[number] {
			return false
		}
	}
	return true
}

// Ground enforces rule 03 ("every number has a source") on a rewrite: a
// headline or dek with a number the source doesn't contain fails the whole
// rewrite, and a body paragraph with one is dropped. Models, small local ones
// most of all, fill gaps with plausible figures; this keeps those off the page.
func Ground(item FeedItem, rewritten RewrittenArticle) (RewrittenArticle, error) {
	source := map[string]bool{}
	for _, number := range numbersIn(item.Title + " " + item.Summary) {
		source[number] = true
	}
	if !grounded(rewritten.Headline, source) || !grounded(rewritten.Dek, source) {
		return RewrittenArticle{}, ErrUngroundedNumber
	}

	kept := make([]Block, 0, len(rewritten.Body))
	for _, block := range rewritten.Body {
		if grounded(block.Heading, source) && grounded(block.Text, source) {
			kept = append(kept, block)
		}
	}
	// Drop a heading left with nothing under it, and a body left with no text.
	var body []Block
	for i, block := range kept {
		if block.Heading != "" && (i+1 == len(kept) || kept[i+1].Heading != "") {
			continue
		}
		body = append(body, block)
	}
	rewritten.Body = nil
	for _, block := range body {
		if block.Text != "" {
			rewritten.Body = body
			break
		}
	}
	return rewritten, nil
}
