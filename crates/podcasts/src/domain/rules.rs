use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use scraper::Html;

use super::{
    BroadcastState, Episode, MIN_EPISODE_LENGTH, PodcastError, SUMMARY_CHARS, Show, YouTubeVideo,
};

static TAG_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<[^>]*>").expect("compile tag pattern"));

pub fn validate_shows(shows: &[Show]) -> Result<(), PodcastError> {
    let mut seen = HashSet::new();
    for (index, show) in shows.iter().enumerate() {
        if show.id.is_empty() || show.name.is_empty() || !seen.insert(show.id.as_str()) {
            return Err(PodcastError::InvalidShows(format!(
                "shows.json entry {index}: needs a unique id and a name"
            )));
        }
        let secure = url::Url::parse(&show.feed_url).is_ok_and(|url| url.scheme() == "https");
        if !show.feed_url.is_empty() && !secure {
            return Err(PodcastError::InvalidShows(format!(
                "shows.json entry {index}: feed_url must be an https URL"
            )));
        }
    }
    Ok(())
}

pub fn newest_first(episodes: &mut [Episode]) {
    episodes.sort_by(|left, right| right.published_at.cmp(&left.published_at));
}

pub fn playlist_episodes(show_id: &str, videos: Vec<YouTubeVideo>) -> Vec<Episode> {
    videos
        .into_iter()
        .filter(|video| video.state == BroadcastState::None && video.duration >= MIN_EPISODE_LENGTH)
        .map(|video| Episode {
            show_id: show_id.to_string(),
            title: video.title.trim().to_string(),
            summary: plain_text(first_paragraph(&video.description), SUMMARY_CHARS),
            published_at: video.published_at,
            duration: video.duration,
            audio_url: String::new(),
            link: format!("https://www.youtube.com/watch?v={}", video.id),
            thumbnail: video.large_thumbnail_url,
            id: video.id,
        })
        .collect()
}

fn first_paragraph(text: &str) -> &str {
    let text = text.trim();
    text.split_once("\n\n").map_or(text, |(first, _)| first)
}

fn unescape_entities(value: &str) -> String {
    Html::parse_fragment(&value.replace('<', "&lt;"))
        .root_element()
        .text()
        .collect()
}

pub fn plain_text(value: &str, limit: usize) -> String {
    let unescaped = unescape_entities(&TAG_PATTERN.replace_all(value, " "));
    let text = unescaped.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    let mut cut = truncate_chars(&text, limit);
    if let Some(space) = cut.rfind(' ')
        && space > limit / 2
    {
        cut = &cut[..space];
    }
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

pub fn truncate_chars(value: &str, limit: usize) -> &str {
    value
        .char_indices()
        .nth(limit)
        .map_or(value, |(end, _)| &value[..end])
}

pub fn https_only(raw: &str) -> String {
    let raw = raw.trim();
    if raw.starts_with("https://") {
        raw.to_string()
    } else {
        String::new()
    }
}

pub fn format_length(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if duration.is_zero() {
        return String::new();
    }
    let (hours, minutes, secs) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_cuts_on_a_word() {
        let got = plain_text(&"word ".repeat(100), 30);
        assert_eq!(got, "word word word word word word…");
    }

    #[test]
    fn plain_text_strips_tags_and_unescapes_like_go() {
        assert_eq!(
            plain_text(
                "<p>Rents &amp; prices&nbsp;&mdash; &#8217;26 &copy</p> 1 < 2 &bogus;",
                300
            ),
            "Rents & prices — ’26 © 1 < 2 &bogus;"
        );
    }

    #[test]
    fn truncating_keeps_whole_characters() {
        assert_eq!(truncate_chars("héllo", 2), "hé");
        assert_eq!(truncate_chars("hi", 5), "hi");
    }

    #[test]
    fn formats_lengths() {
        for (seconds, want) in [(0, ""), (2292, "38:12"), (3725, "1:02:05")] {
            assert_eq!(format_length(Duration::from_secs(seconds)), want);
        }
    }

    #[test]
    fn shows_need_unique_ids_names_and_https_feeds() {
        let show = Show {
            id: "a".to_string(),
            name: "A".to_string(),
            ..Show::default()
        };
        assert!(validate_shows(std::slice::from_ref(&show)).is_ok());
        assert!(validate_shows(&[show.clone(), show.clone()]).is_err());
        let insecure = Show {
            feed_url: "http://example.com/feed".to_string(),
            ..show
        };
        assert!(validate_shows(&[insecure]).is_err());
    }
}
