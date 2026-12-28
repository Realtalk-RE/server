use std::collections::HashMap;

use anyhow::{Context, anyhow};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::web::null_as_default;
use serde::Deserialize;

use super::{client, get_json};
use crate::application::{Fetched, PostSource, one_at_a_time};
use crate::domain::{Account, Entry};

const BASE_URL: &str = "https://www.googleapis.com/youtube/v3";
const KEY_HEADER: &str = "x-goog-api-key";
const CHANNEL_ID_CHARS: usize = 24;
const VIDEOS_PER_CHANNEL: &str = "15";
const THUMBNAIL_SIZES: [&str; 5] = ["maxres", "standard", "high", "medium", "default"];

pub struct YouTubeSource {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

#[derive(Deserialize)]
struct Page<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Channel {
    content_details: ChannelDetails,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChannelDetails {
    related_playlists: Playlists,
}

#[derive(Deserialize)]
struct Playlists {
    uploads: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Upload {
    snippet: Snippet,
    content_details: UploadDetails,
    status: UploadStatus,
}

#[derive(Deserialize)]
struct Snippet {
    #[serde(default, deserialize_with = "null_as_default")]
    title: String,
    #[serde(default, deserialize_with = "null_as_default")]
    description: String,
    #[serde(default, deserialize_with = "null_as_default")]
    thumbnails: HashMap<String, Thumbnail>,
}

#[derive(Deserialize)]
struct Thumbnail {
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadDetails {
    video_id: String,
    video_published_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadStatus {
    privacy_status: String,
}

impl YouTubeSource {
    pub fn new(api_key: impl Into<String>) -> anyhow::Result<Self> {
        Ok(Self {
            api_key: api_key.into(),
            base_url: BASE_URL.to_string(),
            client: client()?,
        })
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> reqwest::RequestBuilder {
        self.client
            .get(format!("{}{path}", self.base_url))
            .query(query)
            .header(KEY_HEADER, &self.api_key)
    }

    async fn uploads(&self, account: &Account) -> anyhow::Result<Vec<Entry>> {
        let channels: Page<Channel> = get_json(self.get(
            "/channels",
            &[
                ("part", "contentDetails"),
                (channel_filter(&account.handle), &account.handle),
            ],
        ))
        .await
        .context("find the channel")?;
        let channel = channels
            .items
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("YouTube has no channel {}", account.handle))?;
        let uploads: Page<Upload> = get_json(self.get(
            "/playlistItems",
            &[
                ("part", "snippet,contentDetails,status"),
                (
                    "playlistId",
                    &channel.content_details.related_playlists.uploads,
                ),
                ("maxResults", VIDEOS_PER_CHANNEL),
            ],
        ))
        .await
        .context("read the uploads")?;
        Ok(uploads.items.into_iter().filter_map(to_entry).collect())
    }
}

fn channel_filter(handle: &str) -> &'static str {
    if handle.len() == CHANNEL_ID_CHARS && handle.starts_with("UC") {
        "id"
    } else {
        "forHandle"
    }
}

fn to_entry(upload: Upload) -> Option<Entry> {
    if upload.status.privacy_status != "public" {
        return None;
    }
    let id = upload.content_details.video_id;
    let image_url = THUMBNAIL_SIZES
        .iter()
        .find_map(|size| upload.snippet.thumbnails.get(*size))
        .map(|thumbnail| thumbnail.url.clone())
        .unwrap_or_default();
    Some(Entry {
        url: format!("https://www.youtube.com/watch?v={id}"),
        id,
        title: upload.snippet.title,
        text: upload.snippet.description,
        image_url,
        published_at: upload.content_details.video_published_at?,
    })
}

#[async_trait]
impl PostSource for YouTubeSource {
    async fn recent(&self, accounts: &[Account]) -> Vec<Fetched> {
        one_at_a_time(accounts, |account| self.uploads(account)).await
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{account, of, serve};
    use super::*;
    use crate::domain::Platform;

    fn answer(target: &str) -> (u16, String) {
        let body = if target.contains("forHandle=gone") {
            r#"{"kind":"youtube#channelListResponse"}"#
        } else if target.starts_with("/channels") {
            r#"{"items":[{"contentDetails":{"relatedPlaylists":{"likes":"","uploads":"UU1"}}}]}"#
        } else {
            assert!(target.contains("playlistId=UU1"), "{target}");
            r#"{"items":[
              {"snippet":{"title":"Buy right","description":"Numbers.","thumbnails":{"default":{"url":"https://i.ytimg.com/d.jpg"},"high":{"url":"https://i.ytimg.com/h.jpg"}}},
               "contentDetails":{"videoId":"abc","videoPublishedAt":"2026-12-20T10:00:00Z"},"status":{"privacyStatus":"public"}},
              {"snippet":{"title":"Private video","description":"","thumbnails":{}},
               "contentDetails":{"videoId":"def"},"status":{"privacyStatus":"private"}}
            ]}"#
        };
        (200, body.to_string())
    }

    #[test]
    fn channels_are_found_by_id_or_handle() {
        assert_eq!(channel_filter("UCVWDbXqQ8cupuVpotWNt2eg"), "id");
        assert_eq!(channel_filter("UCoach"), "forHandle");
    }

    #[tokio::test]
    async fn reads_public_uploads_by_handle() {
        let (base_url, calls) = serve(answer, KEY_HEADER).await;
        let source = YouTubeSource {
            base_url,
            ..YouTubeSource::new("secret").unwrap()
        };
        let accounts = ["coach", "gone"].map(|handle| account(Platform::Youtube, handle));
        let fetched = source.recent(&accounts).await;
        let entries = of(&fetched, "coach").entries.as_ref().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].url, "https://www.youtube.com/watch?v=abc");
        assert_eq!(entries[0].image_url, "https://i.ytimg.com/h.jpg");
        assert!(of(&fetched, "gone").entries.is_err());
        for (target, secret) in calls.lock().unwrap().iter() {
            assert!(!target.contains("secret"));
            assert_eq!(secret.as_deref(), Some("secret"));
        }
    }
}
