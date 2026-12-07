use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{Block, FeedItem, RewrittenArticle};

pub const CITATION_HEADING: &str = "Sources";
const MAX_CITED_TITLE_CHARS: usize = 300;
const UNKNOWN_OUTLET_CITATION: &str = "Original report";

static NUMBER_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9][0-9,]*(?:\.[0-9]+)?").expect("number pattern"));
static PRINTABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}\p{N}\p{P}\p{S} ]$").expect("printable pattern"));

pub fn clip(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        None => text.to_string(),
        Some((end, _)) => text[..end].trim().to_string(),
    }
}

fn go_quote(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\u{7}' => quoted.push_str("\\a"),
            '\u{8}' => quoted.push_str("\\b"),
            '\u{c}' => quoted.push_str("\\f"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            '\u{b}' => quoted.push_str("\\v"),
            _ => {
                let mut buffer = [0u8; 4];
                let code = u32::from(character);
                if PRINTABLE.is_match(character.encode_utf8(&mut buffer)) {
                    quoted.push(character);
                } else if code < 0x20 || code == 0x7f {
                    quoted.push_str(&format!("\\x{code:02x}"));
                } else if code < 0x10000 {
                    quoted.push_str(&format!("\\u{code:04x}"));
                } else {
                    quoted.push_str(&format!("\\U{code:08x}"));
                }
            }
        }
    }
    quoted.push('"');
    quoted
}

pub fn citation(item: &FeedItem) -> String {
    let outlet = match item.source_outlet.trim() {
        "" => UNKNOWN_OUTLET_CITATION,
        outlet => outlet,
    };
    let mut parts = vec![outlet.to_string()];
    let words = item.title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = clip(&words, MAX_CITED_TITLE_CHARS);
    if !title.is_empty() {
        parts.push(go_quote(&title));
    }
    if let Some(published_at) = item.published_at {
        parts.push(published_at.format("%b %-d, %Y").to_string());
    }
    format!("{}. {}", parts.join(", "), item.source_url.trim())
}

pub fn with_citation(mut body: Vec<Block>, item: &FeedItem) -> Vec<Block> {
    if item.source_url.trim().is_empty() {
        return body;
    }
    body.push(Block::heading(CITATION_HEADING));
    body.push(Block::text(citation(item)));
    body
}

fn numbers_in(text: &str) -> impl Iterator<Item = String> + '_ {
    NUMBER_TOKEN
        .find_iter(text)
        .map(|found| found.as_str().replace(',', ""))
}

pub fn ground(item: &FeedItem, mut rewritten: RewrittenArticle) -> Option<RewrittenArticle> {
    let source: HashSet<String> = numbers_in(&format!("{} {}", item.title, item.summary)).collect();
    let grounded = |text: &str| numbers_in(text).all(|number| source.contains(&number));
    if !grounded(&rewritten.headline) || !grounded(&rewritten.dek) {
        return None;
    }
    let kept: Vec<Block> = rewritten
        .body
        .into_iter()
        .filter(|block| grounded(&block.heading) && grounded(&block.text))
        .collect();
    let body: Vec<Block> = kept
        .iter()
        .enumerate()
        .filter(|(index, block)| {
            block.heading.is_empty()
                || kept
                    .get(index + 1)
                    .is_some_and(|next| next.heading.is_empty())
        })
        .map(|(_, block)| block.clone())
        .collect();
    rewritten.body = if body.iter().any(|block| !block.text.is_empty()) {
        body
    } else {
        Vec::new()
    };
    Some(rewritten)
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::*;

    fn item() -> FeedItem {
        FeedItem {
            source_url: "https://news.test/story".to_string(),
            source_outlet: "Test Wire".to_string(),
            title: "Rents  rise\n6.5% in \"Phoenix\"".to_string(),
            summary: "About 1,200 units".to_string(),
            published_at: Some(Utc.with_ymd_and_hms(2026, 3, 4, 23, 0, 0).unwrap()),
            ..FeedItem::default()
        }
    }

    #[test]
    fn citations_name_outlet_title_date_and_link() {
        assert_eq!(
            citation(&item()),
            "Test Wire, \"Rents rise 6.5% in \\\"Phoenix\\\"\", Mar 4, 2026. https://news.test/story"
        );
        let bare = FeedItem {
            source_url: " https://news.test/story ".to_string(),
            ..FeedItem::default()
        };
        assert_eq!(citation(&bare), "Original report. https://news.test/story");
        assert_eq!(go_quote("a\u{200b}b é"), "\"a\\u200bb é\"");
    }

    #[test]
    fn a_missing_link_adds_no_citation() {
        let body = vec![Block::text("Words")];
        assert_eq!(with_citation(body.clone(), &FeedItem::default()), body);
        let cited = with_citation(body, &item());
        assert_eq!(cited.len(), 3);
        assert_eq!(cited[1], Block::heading(CITATION_HEADING));
    }

    #[test]
    fn long_titles_are_clipped_by_characters() {
        let long = FeedItem {
            title: "é".repeat(400),
            ..item()
        };
        assert_eq!(citation(&long).matches('é').count(), 300);
    }

    #[test]
    fn ungrounded_numbers_are_removed() {
        let rewritten = RewrittenArticle {
            headline: "Rents up 6.5%".to_string(),
            dek: "1200 units".to_string(),
            body: vec![
                Block::text("Up 6.5% across 1,200 units."),
                Block::heading("Math"),
                Block::text("That is $450 a month."),
                Block::heading("Why"),
                Block::text("Supply."),
            ],
            ..RewrittenArticle::default()
        };
        let grounded = ground(&item(), rewritten.clone()).unwrap();
        assert_eq!(
            grounded.body,
            vec![
                Block::text("Up 6.5% across 1,200 units."),
                Block::heading("Why"),
                Block::text("Supply."),
            ]
        );
        let headline = RewrittenArticle {
            headline: "Rents up 7%".to_string(),
            ..rewritten.clone()
        };
        assert!(ground(&item(), headline).is_none());
        let empty = RewrittenArticle {
            body: vec![Block::text("9 of them"), Block::heading("Head")],
            ..rewritten
        };
        assert!(ground(&item(), empty).unwrap().body.is_empty());
    }
}
