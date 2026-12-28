use std::collections::HashMap;

use async_trait::async_trait;
use serde::Deserialize;

use super::{client, get_json};
use crate::application::{ShowFeed, ShowFinder};

const BASE_URL: &str = "https://itunes.apple.com";

pub struct AppleShowFinder {
    base_url: String,
    client: reqwest::Client,
}

#[derive(Deserialize)]
struct Lookup {
    results: Vec<Show>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Show {
    collection_id: Option<u64>,
    feed_url: Option<String>,
    artwork_url600: Option<String>,
}

impl AppleShowFinder {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            base_url: BASE_URL.to_string(),
            client: client()?,
        })
    }
}

#[async_trait]
impl ShowFinder for AppleShowFinder {
    async fn feeds(&self, show_ids: &[String]) -> anyhow::Result<HashMap<String, ShowFeed>> {
        let found: Lookup = get_json(
            self.client
                .get(format!("{}/lookup", self.base_url))
                .query(&[("id", show_ids.join(",").as_str()), ("entity", "podcast")]),
        )
        .await?;
        Ok(found
            .results
            .into_iter()
            .filter_map(|show| {
                let feed_url = show.feed_url.filter(|url| url.starts_with("https://"))?;
                let feed = ShowFeed {
                    feed_url,
                    artwork_url: show.artwork_url600.unwrap_or_default(),
                };
                Some((show.collection_id?.to_string(), feed))
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::serve;
    use super::*;

    #[tokio::test]
    async fn finds_every_feed_in_one_request() {
        let answer = |target: &str| {
            assert_eq!(target, "/lookup?id=12%2C34&entity=podcast");
            let body = r#"{"resultCount":2,"results":[
                {"collectionId":12,"feedUrl":"https://show.test/feed","artworkUrl600":"https://show.test/a.jpg"},
                {"collectionId":34}]}"#;
            (200, body.to_string())
        };
        let (base_url, calls) = serve(answer, "authorization").await;
        let finder = AppleShowFinder {
            base_url,
            ..AppleShowFinder::new().unwrap()
        };
        let feeds = finder
            .feeds(&["12".to_string(), "34".to_string()])
            .await
            .unwrap();
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(feeds.len(), 1);
        assert_eq!(feeds["12"].feed_url, "https://show.test/feed");
        assert_eq!(feeds["12"].artwork_url, "https://show.test/a.jpg");
    }
}
