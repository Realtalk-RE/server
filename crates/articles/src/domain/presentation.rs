use std::sync::LazyLock;

use chrono::{DateTime, Utc};
use regex::Regex;
use uuid::Uuid;

use super::Article;

const MAX_SLUG_WORDS: usize = 8;
const ID_LENGTH: usize = 36;
const WORDS_PER_MINUTE: usize = 230;

static SLUG_UNSAFE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[^a-z0-9]+").expect("slug pattern"));

pub fn slug(article: &Article) -> String {
    slug_of(article.id, &article.headline)
}

pub fn slug_of(id: Uuid, headline: &str) -> String {
    let lowered: String = headline
        .chars()
        .map(|character| character.to_lowercase().next().unwrap_or(character))
        .collect();
    let spaced = SLUG_UNSAFE.replace_all(&lowered, " ");
    let words: Vec<&str> = spaced.split_whitespace().take(MAX_SLUG_WORDS).collect();
    if words.is_empty() {
        return id.to_string();
    }
    format!("{}-{}", words.join("-"), id)
}

pub fn id_from_slug(slug: &str) -> Option<Uuid> {
    let start = slug.len().checked_sub(ID_LENGTH)?;
    if start > 0 && slug.as_bytes()[start - 1] != b'-' {
        return None;
    }
    Uuid::parse_str(slug.get(start..)?).ok()
}

pub fn read_minutes(article: &Article) -> usize {
    let count = |text: &str| text.split_whitespace().count();
    let body: usize = article
        .body
        .iter()
        .flat_map(|section| &section.parts)
        .map(|block| count(&block.heading) + count(&block.text))
        .sum();
    let words = count(&article.headline) + count(&article.dek) + body;
    words.div_ceil(WORDS_PER_MINUTE).max(1)
}

pub fn relative_time(published: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let elapsed = now.signed_duration_since(published);
    if elapsed.num_hours() < 1 {
        format!("{}m", elapsed.num_minutes().max(1))
    } else if elapsed.num_hours() < 24 {
        format!("{}h", elapsed.num_hours())
    } else {
        format!("{}d", elapsed.num_hours() / 24)
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;
    use crate::domain::{Block, Section};

    fn article(headline: &str) -> Article {
        Article {
            id: Uuid::new_v4(),
            headline: headline.to_string(),
            ..Article::default()
        }
    }

    #[test]
    fn slugs_keep_eight_words_and_end_in_the_id() {
        let long = article("Phoenix Rents Rise for a Fourth Month: What's Next Now?");
        assert_eq!(
            slug(&long),
            format!("phoenix-rents-rise-for-a-fourth-month-what-{}", long.id)
        );
        let empty = article("!!!");
        assert_eq!(slug(&empty), empty.id.to_string());
    }

    #[test]
    fn ids_are_read_off_the_end_of_a_slug() {
        let story = article("Some headline");
        assert_eq!(id_from_slug(&slug(&story)), Some(story.id));
        assert_eq!(id_from_slug(&story.id.to_string()), Some(story.id));
        for bad in [
            String::new(),
            "short".to_string(),
            format!("x{}", story.id),
            format!("headline-{}x", story.id),
            "é".repeat(30),
        ] {
            assert_eq!(id_from_slug(&bad), None, "{bad}");
        }
    }

    #[test]
    fn read_time_rounds_up_and_never_reads_zero() {
        let mut story = article("one two");
        assert_eq!(read_minutes(&story), 1);
        story.body = vec![Section {
            layout: "stack".to_string(),
            parts: vec![Block::text("word ".repeat(229))],
        }];
        assert_eq!(read_minutes(&story), 2);
    }

    #[test]
    fn relative_times_use_minutes_hours_then_days() {
        let now = Utc::now();
        let cases = [
            (10, "1m"),
            (120, "2m"),
            (3 * 3600 + 5, "3h"),
            (49 * 3600, "2d"),
        ];
        for (seconds, expected) in cases {
            assert_eq!(
                relative_time(now - TimeDelta::seconds(seconds), now),
                expected
            );
        }
    }
}
