use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::web::null_as_default;
use serde::Deserialize;

use super::{client, get_json};
use crate::application::{Fetched, PostSource, one_at_a_time};
use crate::domain::{Account, Entry};

const BASE_URL: &str = "https://graph.facebook.com/v24.0";
const TIME_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%z";

pub struct InstagramSource {
    access_token: String,
    business_id: String,
    base_url: String,
    client: reqwest::Client,
}

#[derive(Deserialize)]
struct Discovery {
    business_discovery: Profile,
}

#[derive(Deserialize)]
struct Profile {
    media: Option<Media>,
}

#[derive(Deserialize)]
struct Media {
    data: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    caption: String,
    #[serde(default, deserialize_with = "null_as_default")]
    media_type: String,
    #[serde(default, deserialize_with = "null_as_default")]
    media_url: String,
    #[serde(default, deserialize_with = "null_as_default")]
    thumbnail_url: String,
    #[serde(default, deserialize_with = "null_as_default")]
    permalink: String,
    timestamp: String,
}

impl InstagramSource {
    pub fn new(
        access_token: impl Into<String>,
        business_id: impl Into<String>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            access_token: access_token.into(),
            business_id: business_id.into(),
            base_url: BASE_URL.to_string(),
            client: client()?,
        })
    }

    async fn media(&self, account: &Account) -> anyhow::Result<Vec<Entry>> {
        let fields = format!(
            "business_discovery.username({}){{media.limit(15){{id,caption,media_type,media_url,thumbnail_url,permalink,timestamp}}}}",
            account.handle
        );
        let found: Discovery = get_json(
            self.client
                .get(format!("{}/{}", self.base_url, self.business_id))
                .query(&[("fields", fields.as_str())])
                .bearer_auth(&self.access_token),
        )
        .await?;
        found
            .business_discovery
            .media
            .map(|media| media.data)
            .unwrap_or_default()
            .into_iter()
            .map(to_entry)
            .collect()
    }
}

fn to_entry(item: Item) -> anyhow::Result<Entry> {
    Ok(Entry {
        id: item.id,
        title: String::new(),
        text: item.caption,
        url: item.permalink,
        image_url: if item.media_type == "VIDEO" {
            item.thumbnail_url
        } else {
            item.media_url
        },
        published_at: DateTime::parse_from_str(&item.timestamp, TIME_FORMAT)
            .with_context(|| format!("read time {:?}", item.timestamp))?
            .with_timezone(&Utc),
    })
}

#[async_trait]
impl PostSource for InstagramSource {
    async fn recent(&self, accounts: &[Account]) -> Vec<Fetched> {
        one_at_a_time(accounts, |account| self.media(account)).await
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{account, of, serve};
    use super::*;
    use crate::domain::Platform;

    #[tokio::test]
    async fn reads_public_business_posts() {
        let answer = |target: &str| {
            if target.contains("personal") {
                return (
                    400,
                    r#"{"error":{"message":"Invalid user id"}}"#.to_string(),
                );
            }
            assert!(
                target.starts_with("/77?fields=business_discovery.username"),
                "{target}"
            );
            let body = r#"{"business_discovery":{"media":{"data":[
              {"id":"1","caption":"Duplex math","media_type":"VIDEO","media_url":"https://cdn.test/v.mp4","thumbnail_url":"https://cdn.test/t.jpg","permalink":"https://www.instagram.com/reel/a/","timestamp":"2026-12-20T10:00:00+0000"},
              {"id":"2","media_type":"IMAGE","media_url":"https://cdn.test/i.jpg","permalink":"https://www.instagram.com/p/b/","timestamp":"2026-12-19T10:00:00+0000"}]}},"id":"77"}"#;
            (200, body.to_string())
        };
        let (base_url, calls) = serve(answer, "authorization").await;
        let source = InstagramSource {
            base_url,
            ..InstagramSource::new("secret", "77").unwrap()
        };
        let accounts = ["coach", "personal"].map(|handle| account(Platform::Instagram, handle));
        let fetched = source.recent(&accounts).await;
        let entries = of(&fetched, "coach").entries.as_ref().unwrap();
        assert_eq!(entries[0].image_url, "https://cdn.test/t.jpg");
        assert_eq!(entries[1].image_url, "https://cdn.test/i.jpg");
        assert_eq!(
            entries[0].published_at.to_rfc3339(),
            "2026-12-20T10:00:00+00:00"
        );
        assert!(of(&fetched, "personal").entries.is_err());
        for (target, secret) in calls.lock().unwrap().iter() {
            assert!(!target.contains("secret"));
            assert_eq!(secret.as_deref(), Some("Bearer secret"));
        }
    }
}
