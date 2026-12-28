use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{client, get_json};
use crate::application::{Fetched, PostSource, one_at_a_time};
use crate::domain::{Account, Entry};

const BASE_URL: &str = "https://public.api.bsky.app";

pub struct BlueskySource {
    base_url: String,
    client: reqwest::Client,
}

#[derive(Deserialize)]
struct AuthorFeed {
    feed: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    post: Post,
    reason: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Post {
    uri: String,
    record: Record,
    embed: Option<Embed>,
    indexed_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct Record {
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct Embed {
    #[serde(default)]
    images: Vec<Picture>,
}

#[derive(Deserialize)]
struct Picture {
    fullsize: String,
}

impl BlueskySource {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            base_url: BASE_URL.to_string(),
            client: client()?,
        })
    }

    async fn posts(&self, account: &Account) -> anyhow::Result<Vec<Entry>> {
        let found: AuthorFeed = get_json(
            self.client
                .get(format!(
                    "{}/xrpc/app.bsky.feed.getAuthorFeed",
                    self.base_url
                ))
                .query(&[
                    ("actor", account.handle.as_str()),
                    ("filter", "posts_no_replies"),
                    ("limit", "30"),
                ]),
        )
        .await?;
        Ok(found
            .feed
            .into_iter()
            .filter(|item| item.reason.is_none())
            .filter_map(|item| to_entry(item.post, &account.handle))
            .collect())
    }
}

fn to_entry(post: Post, handle: &str) -> Option<Entry> {
    let (_, key) = post.uri.rsplit_once('/')?;
    Some(Entry {
        url: format!("https://bsky.app/profile/{handle}/post/{key}"),
        title: String::new(),
        text: post.record.text,
        image_url: post
            .embed
            .and_then(|embed| embed.images.into_iter().next())
            .map(|picture| picture.fullsize)
            .unwrap_or_default(),
        published_at: post.indexed_at,
        id: post.uri,
    })
}

#[async_trait]
impl PostSource for BlueskySource {
    async fn recent(&self, accounts: &[Account]) -> Vec<Fetched> {
        one_at_a_time(accounts, |account| self.posts(account)).await
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{account, of, serve};
    use super::*;
    use crate::domain::Platform;

    #[tokio::test]
    async fn reads_own_posts_and_skips_reposts() {
        let answer = |_: &str| {
            let body = r#"{"feed":[
              {"post":{"uri":"at://did:plc:a/app.bsky.feed.post/3k","record":{"text":"Rents are flat"},"indexedAt":"2026-12-20T10:00:00.123Z",
                "embed":{"$type":"app.bsky.embed.images#view","images":[{"fullsize":"https://cdn.bsky.app/a.jpg","thumb":"t"}]}}},
              {"post":{"uri":"at://did:plc:b/app.bsky.feed.post/9z","record":{"text":"Other"},"indexedAt":"2026-12-20T10:00:00Z"},
               "reason":{"$type":"app.bsky.feed.defs#reasonRepost"}}]}"#;
            (200, body.to_string())
        };
        let (base_url, _) = serve(answer, "authorization").await;
        let source = BlueskySource {
            base_url,
            ..BlueskySource::new().unwrap()
        };
        let fetched = source
            .recent(&[account(Platform::Bluesky, "coach.bsky.social")])
            .await;
        let entries = of(&fetched, "coach.bsky.social").entries.as_ref().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].url,
            "https://bsky.app/profile/coach.bsky.social/post/3k"
        );
        assert_eq!(entries[0].image_url, "https://cdn.bsky.app/a.jpg");
    }
}
