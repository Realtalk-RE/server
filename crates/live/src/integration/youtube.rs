use std::collections::{HashMap, HashSet};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::web::null_as_default;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;

use super::xml::{self, Element};
use crate::application::VideoSource;
use crate::domain::{BroadcastState, ChannelUploads, FeedVideo, LiveError, Video};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE_BYTES: usize = 2 << 20;
const UPLOADS_PLAYLIST_PREFIX: &str = "UU";
const LONG_FORM_PLAYLIST_PREFIX: &str = "UULF";
const MAX_VIDEOS_PER_LOOKUP: usize = 50;
const YOUTUBE_NAMESPACE: &str = "http://www.youtube.com/xml/schemas/2015";

#[derive(Debug, Clone, Default)]
pub struct Config {
    pub api_key: String,
    pub channel_id: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> Self {
        Self {
            api_key: lookup("YOUTUBE_API_KEY").trim().to_string(),
            channel_id: lookup("YOUTUBE_CHANNEL_ID").trim().to_string(),
        }
    }
}

pub struct YouTubeVideoSource {
    config: Config,
    feed_url: String,
    videos_url: String,
    channels_url: String,
    client: reqwest::Client,
    channel_id: Mutex<String>,
}

impl YouTubeVideoSource {
    pub fn new(config: Config) -> Self {
        Self::with_base_urls(
            config,
            "https://www.youtube.com",
            "https://www.googleapis.com",
        )
    }

    pub fn with_base_urls(config: Config, feed_base: &str, api_base: &str) -> Self {
        Self {
            config,
            feed_url: format!("{feed_base}/feeds/videos.xml"),
            videos_url: format!("{api_base}/youtube/v3/videos"),
            channels_url: format!("{api_base}/youtube/v3/channels"),
            client: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .expect("build YouTube HTTP client"),
            channel_id: Mutex::new(String::new()),
        }
    }

    async fn resolve_channel_id(&self) -> Result<String, LiveError> {
        if is_channel_id(&self.config.channel_id) {
            return Ok(self.config.channel_id.clone());
        }
        let mut cached = self.channel_id.lock().await;
        if !cached.is_empty() {
            return Ok(cached.clone());
        }
        let handle = self.config.channel_id.as_str();
        let handle = format!("@{}", handle.strip_prefix('@').unwrap_or(handle));
        let response: ChannelsResponse = self
            .get_json(
                &self.channels_url,
                &[
                    ("part", "id"),
                    ("forHandle", &handle),
                    ("key", &self.config.api_key),
                ],
                "youtube channels.list",
                "decode youtube channels.list",
            )
            .await?;
        let id = response
            .items
            .into_iter()
            .next()
            .map(|item| item.id)
            .filter(|id| !id.is_empty())
            .ok_or(LiveError::UnknownChannel)?;
        cached.clone_from(&id);
        Ok(id)
    }

    async fn feed_entries(&self, name: &str, value: &str) -> Result<Vec<FeedEntry>, LiveError> {
        let body = self
            .get(&self.feed_url, &[(name, value)])
            .await
            .map_err(|error| error.context("youtube uploads feed"))?;
        parse_feed(&body)
            .map_err(|error| LiveError::Decode(error).context("decode youtube uploads feed"))
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        url: &str,
        query: &[(&str, &str)],
        request_context: &'static str,
        decode_context: &'static str,
    ) -> Result<T, LiveError> {
        let body = self
            .get(url, query)
            .await
            .map_err(|error| error.context(request_context))?;
        serde_json::from_slice(&body)
            .map_err(|error| LiveError::Decode(error.to_string()).context(decode_context))
    }

    async fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<Vec<u8>, LiveError> {
        let mut response = self
            .client
            .get(url)
            .query(query)
            .send()
            .await
            .map_err(request_error)?;
        let status = response.status();
        if status != reqwest::StatusCode::OK {
            return Err(LiveError::UnexpectedStatus(status.as_u16()));
        }
        let mut body = Vec::new();
        while body.len() < MAX_RESPONSE_BYTES {
            let Some(chunk) = response.chunk().await.map_err(request_error)? else {
                break;
            };
            body.extend_from_slice(&chunk);
        }
        body.truncate(MAX_RESPONSE_BYTES);
        Ok(body)
    }
}

#[async_trait]
impl VideoSource for YouTubeVideoSource {
    async fn recent_uploads(&self) -> Result<ChannelUploads, LiveError> {
        if self.config.api_key.is_empty() || self.config.channel_id.is_empty() {
            return Ok(ChannelUploads::default());
        }
        let channel_id = self.resolve_channel_id().await?;
        let uploads = self.feed_entries("channel_id", &channel_id).await?;
        let long_form = self
            .feed_entries("playlist_id", &long_form_playlist_id(&channel_id))
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(error = %error, "Read YouTube long-form uploads feed");
                Vec::new()
            });
        Ok(ChannelUploads {
            playlist_id: uploads_playlist_id(&channel_id),
            videos: merge_feed_entries(&[uploads, long_form]),
        })
    }

    async fn videos(&self, ids: &[String]) -> Result<Vec<Video>, LiveError> {
        let joined = ids.join(",");
        let response: VideosResponse = self
            .get_json(
                &self.videos_url,
                &[
                    ("part", "snippet,liveStreamingDetails,contentDetails"),
                    ("id", &joined),
                    ("key", &self.config.api_key),
                ],
                "youtube videos.list",
                "decode youtube videos.list",
            )
            .await?;
        Ok(response.items.into_iter().map(to_video).collect())
    }
}

fn request_error(error: reqwest::Error) -> LiveError {
    LiveError::Request(Box::new(error.without_url()))
}

fn uploads_playlist_id(channel_id: &str) -> String {
    prefixed_playlist_id(UPLOADS_PLAYLIST_PREFIX, channel_id)
}

fn long_form_playlist_id(channel_id: &str) -> String {
    prefixed_playlist_id(LONG_FORM_PLAYLIST_PREFIX, channel_id)
}

fn prefixed_playlist_id(prefix: &str, channel_id: &str) -> String {
    let suffix = channel_id.strip_prefix("UC").unwrap_or(channel_id);
    format!("{prefix}{suffix}")
}

fn is_channel_id(value: &str) -> bool {
    value.len() == 24 && value.starts_with("UC")
}

#[derive(Default)]
struct FeedEntry {
    video_id: String,
    short: bool,
}

fn parse_feed(body: &[u8]) -> Result<Vec<FeedEntry>, String> {
    let root = xml::parse(body)?;
    Ok(root.children_named("entry").map(feed_entry).collect())
}

fn feed_entry(entry: &Element) -> FeedEntry {
    let video_id = entry
        .children_named("videoId")
        .filter(|child| child.namespace == YOUTUBE_NAMESPACE)
        .last()
        .map(|child| child.text.clone())
        .unwrap_or_default();
    let short = entry.children_named("link").any(|link| {
        link.attribute("rel") == Some("alternate")
            && link
                .attribute("href")
                .is_some_and(|href| href.contains("/shorts/"))
    });
    FeedEntry { video_id, short }
}

fn merge_feed_entries(feeds: &[Vec<FeedEntry>]) -> Vec<FeedVideo> {
    let mut seen = HashSet::new();
    feeds
        .iter()
        .flatten()
        .filter(|entry| !entry.video_id.is_empty() && seen.insert(entry.video_id.as_str()))
        .take(MAX_VIDEOS_PER_LOOKUP)
        .map(|entry| FeedVideo {
            id: entry.video_id.clone(),
            short: entry.short,
        })
        .collect()
}

#[derive(Deserialize)]
struct ChannelsResponse {
    #[serde(default, deserialize_with = "null_as_default")]
    items: Vec<ChannelItem>,
}

#[derive(Deserialize)]
struct ChannelItem {
    #[serde(default, deserialize_with = "null_as_default")]
    id: String,
}

#[derive(Deserialize)]
struct VideosResponse {
    #[serde(default, deserialize_with = "null_as_default")]
    items: Vec<VideoResource>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct VideoResource {
    #[serde(deserialize_with = "null_as_default")]
    id: String,
    #[serde(deserialize_with = "null_as_default")]
    snippet: Snippet,
    live_streaming_details: Option<LiveStreamingDetails>,
    #[serde(deserialize_with = "null_as_default")]
    content_details: ContentDetails,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Snippet {
    #[serde(deserialize_with = "null_as_default")]
    title: String,
    #[serde(deserialize_with = "null_as_default")]
    channel_title: String,
    #[serde(deserialize_with = "null_as_default")]
    published_at: String,
    #[serde(deserialize_with = "null_as_default")]
    live_broadcast_content: String,
    #[serde(deserialize_with = "null_as_default")]
    thumbnails: HashMap<String, Option<Thumbnail>>,
}

#[derive(Deserialize)]
struct Thumbnail {
    #[serde(default, deserialize_with = "null_as_default")]
    url: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LiveStreamingDetails {
    #[serde(deserialize_with = "null_as_default")]
    actual_start_time: String,
    #[serde(deserialize_with = "null_as_default")]
    actual_end_time: String,
    #[serde(deserialize_with = "null_as_default")]
    concurrent_viewers: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ContentDetails {
    #[serde(deserialize_with = "null_as_default")]
    duration: String,
}

fn to_video(item: VideoResource) -> Video {
    let details = item.live_streaming_details.unwrap_or_default();
    let thumbnails = &item.snippet.thumbnails;
    Video {
        id: item.id,
        state: BroadcastState::parse(&item.snippet.live_broadcast_content),
        published_at: parse_time(&item.snippet.published_at),
        duration: parse_iso_duration(&item.content_details.duration),
        thumbnail_url: first_thumbnail(thumbnails, &["medium", "high", "default"]),
        large_thumbnail_url: first_thumbnail(
            thumbnails,
            &["maxres", "standard", "high", "medium", "default"],
        ),
        started_at: parse_time(&details.actual_start_time),
        ended_at: parse_time(&details.actual_end_time),
        viewers: details.concurrent_viewers.parse().unwrap_or(0),
        title: item.snippet.title,
        channel: item.snippet.channel_title,
        short: false,
    }
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.to_utc())
}

fn parse_iso_duration(value: &str) -> Duration {
    let Some(rest) = value.strip_prefix('P') else {
        return Duration::ZERO;
    };
    let mut total: u64 = 0;
    let mut number: u64 = 0;
    let mut in_time = false;
    for character in rest.chars() {
        let unit = match character {
            '0'..='9' => {
                number = number
                    .saturating_mul(10)
                    .saturating_add(u64::from(character) - u64::from('0'));
                continue;
            }
            'T' => {
                in_time = true;
                continue;
            }
            'D' if !in_time => 24 * 60 * 60,
            'H' if in_time => 60 * 60,
            'M' if in_time => 60,
            'S' if in_time => 1,
            _ => return Duration::ZERO,
        };
        total = total.saturating_add(number.saturating_mul(unit));
        number = 0;
    }
    Duration::from_secs(total)
}

fn first_thumbnail(thumbnails: &HashMap<String, Option<Thumbnail>>, sizes: &[&str]) -> String {
    sizes
        .iter()
        .filter_map(|size| thumbnails.get(*size)?.as_ref())
        .find(|thumbnail| thumbnail.url.starts_with("https://"))
        .map(|thumbnail| thumbnail.url.clone())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "youtube_test.rs"]
mod tests;
