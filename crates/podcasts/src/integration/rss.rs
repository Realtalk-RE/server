use std::time::Duration;

use async_trait::async_trait;

use super::xml::{self, Element};
use crate::application::FeedReader;
use crate::domain::{
    Episode, MAX_FEED_BYTES, PodcastError, SUMMARY_CHARS, Show, https_only, parse_itunes_duration,
    parse_pub_date, plain_text,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const ITUNES_NAMESPACE: &str = "http://www.itunes.com/dtds/podcast-1.0.dtd";

pub struct RssReader {
    client: reqwest::Client,
}

impl RssReader {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .expect("build RSS HTTP client"),
        }
    }
}

impl Default for RssReader {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl FeedReader for RssReader {
    async fn episodes(&self, show: &Show) -> Result<Vec<Episode>, PodcastError> {
        let response = self
            .client
            .get(&show.feed_url)
            .send()
            .await
            .map_err(|error| request_error(error).context("download feed"))?;
        let status = response.status();
        if status != reqwest::StatusCode::OK {
            return Err(PodcastError::UnexpectedStatus(status.as_u16()).context("download feed"));
        }
        let body = read_limited(response, MAX_FEED_BYTES)
            .await
            .map_err(|error| error.context("read feed"))?;
        parse_rss(&body, &show.id)
    }
}

pub(super) fn request_error(error: reqwest::Error) -> PodcastError {
    PodcastError::Request(Box::new(error.without_url()))
}

pub(super) async fn read_limited(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, PodcastError> {
    let mut body = Vec::new();
    while body.len() < limit {
        let Some(chunk) = response.chunk().await.map_err(request_error)? else {
            break;
        };
        body.extend_from_slice(&chunk);
    }
    body.truncate(limit);
    Ok(body)
}

#[derive(Default)]
struct Item<'a> {
    title: &'a str,
    link: &'a str,
    guid: &'a str,
    pub_date: &'a str,
    description: &'a str,
    summary: &'a str,
    duration: &'a str,
    enclosure_url: &'a str,
}

fn read_item(element: &Element) -> Item<'_> {
    let mut item = Item::default();
    for child in &element.children {
        let itunes = child.namespace == ITUNES_NAMESPACE;
        let text = child.text.as_str();
        match child.local.as_str() {
            "title" => item.title = text,
            "link" => item.link = text,
            "guid" => item.guid = text,
            "pubDate" => item.pub_date = text,
            "description" => item.description = text,
            "summary" if itunes => item.summary = text,
            "duration" if itunes => item.duration = text,
            "enclosure" => {
                if let Some(url) = child.attribute("url") {
                    item.enclosure_url = url;
                }
            }
            _ => {}
        }
    }
    item
}

fn parse_rss(body: &[u8], show_id: &str) -> Result<Vec<Episode>, PodcastError> {
    let root =
        xml::parse(body).map_err(|error| PodcastError::Parse(error).context("parse feed"))?;
    Ok(root
        .children_named("channel")
        .flat_map(|channel| channel.children_named("item"))
        .filter_map(|element| to_episode(read_item(element), show_id))
        .collect())
}

fn to_episode(item: Item<'_>, show_id: &str) -> Option<Episode> {
    let audio = item.enclosure_url.trim();
    if !audio.starts_with("https://") {
        return None;
    }
    let id = match item.guid.trim() {
        "" => audio,
        guid => guid,
    };
    let summary = if item.summary.trim().is_empty() {
        item.description
    } else {
        item.summary
    };
    Some(Episode {
        id: id.to_string(),
        show_id: show_id.to_string(),
        title: item.title.trim().to_string(),
        summary: plain_text(summary, SUMMARY_CHARS),
        published_at: parse_pub_date(item.pub_date),
        duration: parse_itunes_duration(item.duration),
        audio_url: audio.to_string(),
        link: https_only(item.link),
        thumbnail: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::StatusCode;
    use axum::routing::get;

    use super::*;

    const SAMPLE_FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
<channel>
  <title>The Rent Report</title>
  <item>
    <title>Phoenix rents vs prices</title>
    <guid>ep-2</guid>
    <link>https://podcasts.example.com/ep-2</link>
    <pubDate>Tue, 10 Nov 2026 12:00:00 +0000</pubDate>
    <description>&lt;p&gt;Why Phoenix rents keep &lt;b&gt;rising&lt;/b&gt; while prices fall.&lt;/p&gt;</description>
    <itunes:duration>38:12</itunes:duration>
    <enclosure url="https://cdn.example.com/ep-2.mp3" type="audio/mpeg" length="1"/>
  </item>
  <item>
    <title>Older</title>
    <guid>ep-1</guid>
    <pubDate>Mon, 02 Nov 2026 12:00:00 +0000</pubDate>
    <itunes:summary><![CDATA[Plain summary.]]></itunes:summary>
    <itunes:duration>2292</itunes:duration>
    <enclosure url="https://cdn.example.com/ep-1.mp3" type="audio/mpeg" length="1"/>
  </item>
  <item>
    <title>No audio</title>
    <enclosure url="http://insecure.example.com/x.mp3" type="audio/mpeg"/>
  </item>
</channel>
</rss>"#;

    #[test]
    fn parses_rss_and_skips_insecure_audio() {
        let episodes = parse_rss(SAMPLE_FEED.as_bytes(), "rent-report").unwrap();
        assert_eq!(episodes.len(), 2);
        let first = &episodes[0];
        assert_eq!(first.id, "ep-2");
        assert_eq!(
            first.summary,
            "Why Phoenix rents keep rising while prices fall."
        );
        assert_eq!(first.duration, Duration::from_secs(2292));
        assert_eq!(first.audio_url, "https://cdn.example.com/ep-2.mp3");
        assert_eq!(first.link, "https://podcasts.example.com/ep-2");
        assert!(first.published_at.is_some());
        assert_eq!(episodes[1].summary, "Plain summary.");
        assert_eq!(episodes[1].duration, Duration::from_secs(2292));
    }

    #[tokio::test]
    async fn downloads_a_feed_and_reports_bad_statuses() {
        let router = Router::new()
            .route("/feed", get(|| async { SAMPLE_FEED }))
            .route("/down", get(|| async { StatusCode::BAD_GATEWAY }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await });

        let mut show = Show {
            id: "a".to_string(),
            feed_url: format!("{base}/feed"),
            ..Show::default()
        };
        assert_eq!(RssReader::new().episodes(&show).await.unwrap().len(), 2);
        show.feed_url = format!("{base}/down");
        let error = RssReader::new().episodes(&show).await.unwrap_err();
        assert_eq!(error.to_string(), "download feed: unexpected status 502");
    }
}
