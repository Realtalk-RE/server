use std::collections::{HashMap, HashSet};
use std::time::Duration;

use async_trait::async_trait;
use chrono::DateTime;
use rt_core::web::null_as_default;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::rss::{read_limited, request_error};
use crate::application::PlaylistSource;
use crate::domain::{
    BroadcastState, MAX_EPISODES, MAX_FEED_BYTES, PodcastError, YOUTUBE_PAGE_SIZE, YouTubeVideo,
    parse_iso_duration, truncate_chars,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const BASE_URL: &str = "https://www.googleapis.com/youtube/v3";
const MAX_STORED_TITLE_CHARS: usize = 500;
const MAX_STORED_DESCRIPTION_CHARS: usize = 10_000;

pub fn youtube_api_key_from_env() -> String {
    std::env::var("YOUTUBE_API_KEY").unwrap_or_default()
}

pub struct YouTubePlaylistReader {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl YouTubePlaylistReader {
    pub fn new(api_key: &str) -> Self {
        Self::with_base_url(api_key, BASE_URL)
    }

    pub fn with_base_url(api_key: &str, base_url: &str) -> Self {
        Self {
            api_key: api_key.trim().to_string(),
            base_url: base_url.to_string(),
            client: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .expect("build YouTube HTTP client"),
        }
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, PodcastError> {
        let response = self
            .client
            .get(format!("{}{path}", self.base_url))
            .query(query)
            .send()
            .await
            .map_err(request_error)?;
        let status = response.status();
        if status != reqwest::StatusCode::OK {
            return Err(PodcastError::UnexpectedStatus(status.as_u16()));
        }
        let body = read_limited(response, MAX_FEED_BYTES).await?;
        serde_json::from_slice(&body).map_err(|error| PodcastError::Parse(error.to_string()))
    }

    fn require_key(&self) -> Result<(), PodcastError> {
        if self.api_key.is_empty() {
            return Err(PodcastError::YouTubeDisabled);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaylistItemsResponse {
    #[serde(default, deserialize_with = "null_as_default")]
    next_page_token: String,
    #[serde(default, deserialize_with = "null_as_default")]
    items: Vec<PlaylistItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaylistItem {
    #[serde(default, deserialize_with = "null_as_default")]
    content_details: PlaylistContentDetails,
    #[serde(default, deserialize_with = "null_as_default")]
    status: PlaylistStatus,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PlaylistContentDetails {
    #[serde(deserialize_with = "null_as_default")]
    video_id: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PlaylistStatus {
    #[serde(deserialize_with = "null_as_default")]
    privacy_status: String,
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
    #[serde(deserialize_with = "null_as_default")]
    content_details: VideoContentDetails,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Snippet {
    #[serde(deserialize_with = "null_as_default")]
    title: String,
    #[serde(deserialize_with = "null_as_default")]
    description: String,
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
#[serde(default)]
struct VideoContentDetails {
    #[serde(deserialize_with = "null_as_default")]
    duration: String,
}

#[async_trait]
impl PlaylistSource for YouTubePlaylistReader {
    async fn playlist_video_ids(&self, playlist_id: &str) -> Result<Vec<String>, PodcastError> {
        self.require_key()?;
        let page_size = YOUTUBE_PAGE_SIZE.to_string();
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        let mut page_token = String::new();
        while ids.len() < MAX_EPISODES {
            let mut query = vec![
                ("part", "contentDetails,status"),
                ("playlistId", playlist_id),
                ("maxResults", page_size.as_str()),
                ("key", self.api_key.as_str()),
            ];
            if !page_token.is_empty() {
                query.push(("pageToken", page_token.as_str()));
            }
            let page: PlaylistItemsResponse = self
                .get_json("/playlistItems", &query)
                .await
                .map_err(|error| error.context("youtube playlistItems.list"))?;
            for item in page.items {
                let id = item.content_details.video_id;
                if id.is_empty()
                    || item.status.privacy_status != "public"
                    || ids.len() == MAX_EPISODES
                    || !seen.insert(id.clone())
                {
                    continue;
                }
                ids.push(id);
            }
            if page.next_page_token.is_empty() {
                break;
            }
            page_token = page.next_page_token;
        }
        Ok(ids)
    }

    async fn videos(&self, ids: &[String]) -> Result<Vec<YouTubeVideo>, PodcastError> {
        self.require_key()?;
        let joined = ids.join(",");
        let response: VideosResponse = self
            .get_json(
                "/videos",
                &[
                    ("part", "snippet,contentDetails"),
                    ("id", &joined),
                    ("key", &self.api_key),
                ],
            )
            .await
            .map_err(|error| error.context("youtube videos.list"))?;
        Ok(response.items.into_iter().filter_map(to_video).collect())
    }
}

fn to_video(item: VideoResource) -> Option<YouTubeVideo> {
    let state = BroadcastState::parse(&item.snippet.live_broadcast_content)?;
    if item.id.is_empty() {
        return None;
    }
    let snippet = item.snippet;
    Some(YouTubeVideo {
        id: item.id,
        title: truncate_chars(&snippet.title, MAX_STORED_TITLE_CHARS).to_string(),
        description: truncate_chars(&snippet.description, MAX_STORED_DESCRIPTION_CHARS).to_string(),
        channel_title: truncate_chars(&snippet.channel_title, MAX_STORED_TITLE_CHARS).to_string(),
        published_at: DateTime::parse_from_rfc3339(&snippet.published_at)
            .ok()
            .map(|time| time.to_utc()),
        duration: parse_iso_duration(&item.content_details.duration),
        state,
        thumbnail_url: first_thumbnail(&snippet.thumbnails, &["medium", "high", "default"]),
        large_thumbnail_url: first_thumbnail(
            &snippet.thumbnails,
            &["maxres", "standard", "high", "medium", "default"],
        ),
    })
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
