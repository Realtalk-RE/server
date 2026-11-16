package articles

import (
	"net/url"
	"strings"
	"unicode"
)

// The filter steps between fetching and rewriting: clean up links, drop
// junk, keep only real estate from broad sources, and drop the same story
// told by a second outlet. All rules, no model calls, so a dropped item costs
// nothing.

// trackingParams are query keys that only track clicks; two links that differ
// only by these are the same article.
var trackingParams = map[string]bool{
	"fbclid": true, "gclid": true, "dclid": true, "msclkid": true, "mc_cid": true,
	"mc_eid": true, "ocid": true, "cmpid": true, "ref": true, "ref_src": true,
	"src": true, "smid": true, "s": true, "t": true,
}

// CanonicalURL lowercases the host, drops "www.", the fragment, tracking
// params (utm_* and trackingParams) and a trailing slash. It returns the input
// unchanged if it doesn't parse as an http(s) URL.
func CanonicalURL(raw string) string {
	raw = strings.TrimSpace(raw)
	parsed, err := url.Parse(raw)
	if err != nil || (parsed.Scheme != "http" && parsed.Scheme != "https") || parsed.Host == "" {
		return raw
	}
	parsed.Scheme = "https"
	parsed.Host = strings.TrimPrefix(strings.ToLower(parsed.Host), "www.")
	parsed.Fragment = ""
	query := parsed.Query()
	for key := range query {
		lower := strings.ToLower(key)
		if strings.HasPrefix(lower, "utm_") || trackingParams[lower] {
			query.Del(key)
		}
	}
	parsed.RawQuery = query.Encode()
	if len(parsed.Path) > 1 {
		parsed.Path = strings.TrimSuffix(parsed.Path, "/")
	}
	parsed.RawPath = ""
	return parsed.String()
}

// blockedPhrases mark items that aren't news: ads, events, and celebrity
// home gossip. Matched on whole words against the title and summary.
var blockedPhrases = []string{
	"sponsored", "paid content", "partner content", "presented by", "advertorial",
	"obituary", "obituaries", "horoscope", "celebrity", "celebrities", "kardashian",
	"giveaway", "webinar", "register now", "sign up now", "promo code",
	// celebrity homes
	"mansion", "mansions", "net worth", "where does", "real estate empire", "lists home",
	"lists mansion", "celebrity home",
	// filings and corporate calendar notices
	"form 10-q", "form 10-k", "form 8-k", "form 4", "form 13f", "earnings release date",
	"conference call", "to announce", "announces date", "dividend declaration",
	// listicles and roundups that aren't one story
	"best real estate agent", "survey results", "latest real estate transactions",
}

// minTitleWords drops section labels posing as headlines ("REAL ESTATE").
const minTitleWords = 4

// realEstateExact and realEstatePrefixes are what a broad source's item must
// mention to be kept. Exact terms match whole words or phrases ("rent" must
// not match "current"); prefixes match the start of a word ("foreclos" →
// foreclosure, foreclosed).
var realEstateExact = []string{
	"real estate", "realty", "realtor", "realtors", "housing", "home prices", "home price",
	"home sales", "home sale", "homeowner", "homeowners", "homebuilder", "homebuilders",
	"mortgage", "mortgages", "rent", "rents", "rental", "rentals", "renter", "renters",
	"landlord", "landlords", "tenant", "tenants", "apartment", "apartments", "multifamily",
	"single-family", "property", "properties", "reit", "reits", "eviction", "evictions",
	"zoning", "condo", "condos", "cap rate", "cap rates", "1031", "fannie mae",
	"freddie mac", "fha", "hud", "office space", "office market", "office building",
	"office buildings", "office tower", "industrial real estate", "cre",
	"commercial real estate", "down payment", "closing costs", "starter home",
	"starter homes", "housing market", "homebuilding", "house flipping", "airbnb",
	"short-term rental", "short-term rentals", "hoa", "real estate agent", "brokerage",
}

var realEstatePrefixes = []string{
	"foreclos", "refinanc", "homebuy", "homeown", "mortgag", "landlord", "propert",
	"apartment", "multifamil", "redevelop",
}

// normalizeWords lowercases text and turns everything that isn't a letter,
// digit or hyphen into single spaces, padded with a space at each end so
// " term " matches whole words.
func normalizeWords(text string) string {
	var builder strings.Builder
	builder.WriteByte(' ')
	space := true
	for _, r := range strings.ToLower(text) {
		if unicode.IsLetter(r) || unicode.IsDigit(r) || r == '-' {
			builder.WriteRune(r)
			space = false
		} else if !space {
			builder.WriteByte(' ')
			space = true
		}
	}
	if !space {
		builder.WriteByte(' ')
	}
	return builder.String()
}

// isBlocked reports whether an item looks like an ad, event, gossip, a filing
// or a bare section label.
func isBlocked(item FeedItem) bool {
	if len(strings.Fields(normalizeWords(item.Title))) < minTitleWords {
		return true
	}
	text := normalizeWords(item.Title + " " + item.Summary)
	for _, phrase := range blockedPhrases {
		if strings.Contains(text, " "+phrase+" ") {
			return true
		}
	}
	return false
}

// mentionsRealEstate reports whether an item's title or summary uses a real
// estate term.
func mentionsRealEstate(item FeedItem) bool {
	text := normalizeWords(item.Title + " " + item.Summary)
	for _, term := range realEstateExact {
		if strings.Contains(text, " "+term+" ") {
			return true
		}
	}
	for _, prefix := range realEstatePrefixes {
		if strings.Contains(text, " "+prefix) {
			return true
		}
	}
	return false
}

// titleStopWords carry no meaning for "is this the same story".
var titleStopWords = map[string]bool{
	"the": true, "and": true, "for": true, "with": true, "from": true, "that": true,
	"this": true, "into": true, "after": true, "over": true, "its": true, "are": true,
	"was": true, "has": true, "have": true, "will": true, "new": true, "how": true,
	"why": true, "what": true, "who": true, "says": true, "say": true, "amid": true,
	"as": true, "at": true, "by": true, "in": true, "of": true, "on": true, "to": true,
}

// titleWords is the set of meaningful words in a headline.
func titleWords(title string) map[string]bool {
	words := map[string]bool{}
	for _, word := range strings.Fields(normalizeWords(title)) {
		word = strings.Trim(word, "-")
		if len(word) < 3 || titleStopWords[word] {
			continue
		}
		words[word] = true
	}
	return words
}

// sameStory reports whether two headlines share most of their words — the
// same news from two outlets ("Fed holds rates steady" / "Fed holds rates
// steady again in November"). Short headlines never match, so two unrelated
// three-word titles can't collide.
func sameStory(a, b map[string]bool) bool {
	if len(a) < 4 || len(b) < 4 {
		return false
	}
	shared := 0
	for word := range a {
		if b[word] {
			shared++
		}
	}
	smaller := min(len(a), len(b))
	return float64(shared)/float64(smaller) >= 0.7
}
