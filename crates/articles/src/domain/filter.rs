use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{FeedItem, GoUrl};

const MIN_TITLE_WORDS: usize = 4;
const MIN_STORY_WORDS: usize = 4;
const SAME_STORY_SHARE: f64 = 0.7;

const TRACKING_PARAMS: [&str; 14] = [
    "fbclid", "gclid", "dclid", "msclkid", "mc_cid", "mc_eid", "ocid", "cmpid", "ref", "ref_src",
    "src", "smid", "s", "t",
];

const BLOCKED_PHRASES: [&str; 37] = [
    "sponsored",
    "paid content",
    "partner content",
    "presented by",
    "advertorial",
    "obituary",
    "obituaries",
    "horoscope",
    "celebrity",
    "celebrities",
    "kardashian",
    "giveaway",
    "webinar",
    "register now",
    "sign up now",
    "promo code",
    "mansion",
    "mansions",
    "net worth",
    "where does",
    "real estate empire",
    "lists home",
    "lists mansion",
    "celebrity home",
    "form 10-q",
    "form 10-k",
    "form 8-k",
    "form 4",
    "form 13f",
    "earnings release date",
    "conference call",
    "to announce",
    "announces date",
    "dividend declaration",
    "best real estate agent",
    "survey results",
    "latest real estate transactions",
];

const REAL_ESTATE_EXACT: [&str; 78] = [
    "real estate",
    "realty",
    "realtor",
    "realtors",
    "housing",
    "home prices",
    "home price",
    "home sales",
    "home sale",
    "homeowner",
    "homeowners",
    "homebuilder",
    "homebuilders",
    "mortgage",
    "mortgages",
    "rent",
    "rents",
    "rental",
    "rentals",
    "renter",
    "renters",
    "landlord",
    "landlords",
    "tenant",
    "tenants",
    "apartment",
    "apartments",
    "multifamily",
    "single-family",
    "property",
    "properties",
    "reit",
    "reits",
    "eviction",
    "evictions",
    "zoning",
    "condo",
    "condos",
    "cap rate",
    "cap rates",
    "1031",
    "fannie mae",
    "freddie mac",
    "fha",
    "hud",
    "office space",
    "office market",
    "office building",
    "office buildings",
    "office tower",
    "industrial real estate",
    "cre",
    "commercial real estate",
    "down payment",
    "closing costs",
    "starter home",
    "starter homes",
    "housing market",
    "homebuilding",
    "house flipping",
    "airbnb",
    "short-term rental",
    "short-term rentals",
    "hoa",
    "real estate agent",
    "brokerage",
    "home insurance",
    "insurance crisis",
    "home buyer",
    "home buyers",
    "vrbo",
    "fhfa",
    "cfpb",
    "respa",
    "fastest-growing cities",
    "fastest growing cities",
    "hottest cities",
    "best cities",
];

const REAL_ESTATE_PREFIXES: [&str; 10] = [
    "foreclos",
    "refinanc",
    "homebuy",
    "homeown",
    "mortgag",
    "landlord",
    "propert",
    "apartment",
    "multifamil",
    "redevelop",
];

const TITLE_STOP_WORDS: [&str; 31] = [
    "the", "and", "for", "with", "from", "that", "this", "into", "after", "over", "its", "are",
    "was", "has", "have", "will", "new", "how", "why", "what", "who", "says", "say", "amid", "as",
    "at", "by", "in", "of", "on", "to",
];

static WORD_BREAKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{Nd}\-]+").expect("word pattern"));

pub fn canonical_url(raw: &str) -> String {
    let raw = raw.trim();
    let Some(mut parsed) = GoUrl::parse(raw) else {
        return raw.to_string();
    };
    if (parsed.scheme != "http" && parsed.scheme != "https") || parsed.host.is_empty() {
        return raw.to_string();
    }
    parsed.scheme = "https".to_string();
    parsed.lowercase_host_without_www();
    parsed.clear_fragment();
    parsed.rewrite_query(|key| {
        let lower = key.to_lowercase();
        !lower.starts_with("utm_") && !TRACKING_PARAMS.contains(&lower.as_str())
    });
    parsed.trim_trailing_slash();
    parsed.to_string()
}

fn normalize_words(text: &str) -> String {
    let lowered: String = text
        .chars()
        .map(|character| character.to_lowercase().next().unwrap_or(character))
        .collect();
    let spaced = WORD_BREAKS.replace_all(&lowered, " ");
    match spaced.trim_matches(' ') {
        "" => " ".to_string(),
        words => format!(" {words} "),
    }
}

fn mentions_any(text: &str, terms: &[&str]) -> bool {
    terms.iter().any(|term| text.contains(&format!(" {term} ")))
}

pub fn is_blocked(item: &FeedItem) -> bool {
    if normalize_words(&item.title).split_whitespace().count() < MIN_TITLE_WORDS {
        return true;
    }
    let text = normalize_words(&format!("{} {}", item.title, item.summary));
    mentions_any(&text, &BLOCKED_PHRASES)
}

pub fn mentions_real_estate(item: &FeedItem) -> bool {
    let text = normalize_words(&format!("{} {}", item.title, item.summary));
    mentions_any(&text, &REAL_ESTATE_EXACT)
        || REAL_ESTATE_PREFIXES
            .iter()
            .any(|prefix| text.contains(&format!(" {prefix}")))
}

pub fn title_words(title: &str) -> HashSet<String> {
    normalize_words(title)
        .split_whitespace()
        .map(|word| word.trim_matches('-'))
        .filter(|word| word.len() >= 3 && !TITLE_STOP_WORDS.contains(word))
        .map(str::to_string)
        .collect()
}

pub fn same_story(first: &HashSet<String>, second: &HashSet<String>) -> bool {
    if first.len() < MIN_STORY_WORDS || second.len() < MIN_STORY_WORDS {
        return false;
    }
    let shared = first.intersection(second).count();
    let smaller = first.len().min(second.len());
    shared as f64 / smaller as f64 >= SAME_STORY_SHARE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str) -> FeedItem {
        FeedItem {
            title: title.to_string(),
            ..FeedItem::default()
        }
    }

    #[test]
    fn urls_are_canonicalised_like_go() {
        let cases = [
            (
                "https://www.Example.com/a/story/?utm_source=x&utm_medium=y#top",
                "https://example.com/a/story",
            ),
            (
                "http://example.com/story?id=7&fbclid=abc",
                "https://example.com/story?id=7",
            ),
            ("https://example.com/", "https://example.com/"),
            (" not a url ", "not a url"),
            (
                "HTTP://WWW.A.TEST:80/p%2Fq/%7e?b=2&a=x+y&a=%zz&c;d=1&S=1",
                "https://a.test:80/p/q/~?a=x+y&b=2",
            ),
            ("https://a.test/x?", "https://a.test/x?"),
            (
                "https://a.test/caf\u{e9} 1|",
                "https://a.test/caf%C3%A9%201%7C",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(canonical_url(input), expected, "{input}");
        }
    }

    #[test]
    fn real_estate_terms_match_whole_words() {
        for title in [
            "Phoenix rents rise for a fourth month",
            "Mortgage rates fall to 6.5%",
            "Blackstone buys 3,000 apartments in Texas",
            "Foreclosures climb in Florida",
            "Office market vacancy hits a record",
            "8 more states now at risk of a home insurance crisis",
            "The 10 Fastest-Growing Cities in the U.S.",
        ] {
            assert!(mentions_real_estate(&item(title)), "{title}");
        }
        for title in [
            "Current events: the parent company reports earnings",
            "Taylor Swift announces a new tour",
            "Software developer acquisition closes",
        ] {
            assert!(!mentions_real_estate(&item(title)), "{title}");
        }
    }

    #[test]
    fn ads_gossip_filings_and_labels_are_blocked() {
        for title in [
            "Sponsored: the best mortgage app in town",
            "Inside the celebrity mansion market",
            "Inside Bill Belichick's Estimated $15 Million Nantucket Real Estate Empire",
            "Where Does Joe Burrow Live? Unpacking His Real Estate Portfolio",
            "Form 10-Q Starwood Real Estate For: Sep 30",
            "REAL ESTATE",
        ] {
            assert!(is_blocked(&item(title)), "{title}");
        }
        assert!(!is_blocked(&item(
            "Austin insurance quotes jump at renewal"
        )));
    }

    #[test]
    fn the_same_story_needs_most_words_shared() {
        let first = title_words("Fed holds interest rates steady as mortgage costs ease");
        let second = title_words("Fed holds interest rates steady; mortgage costs ease slightly");
        let other = title_words("Phoenix apartment rents climb for fourth straight month");
        assert!(same_story(&first, &second));
        assert!(!same_story(&first, &other));
        let short = title_words("Rates fall");
        assert!(!same_story(&short, &short));
    }
}
