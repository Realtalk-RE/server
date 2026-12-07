use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use regex::Regex;
use reqwest::header;
use serde::Deserialize;

use super::feed_time::parse_rfc3339;
use super::feeds::outlet_from_url;
use super::{USER_AGENT, read_capped};
use crate::application::FeedFetcher;
use crate::domain::{FeedItem, GoUrl, path_escape};

const X_API_BASE: &str = "https://api.x.com/2";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BODY_BYTES: usize = 5 << 20;
const MAX_ERROR_BYTES: usize = 200;

static SHORT_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https?://[^\t\n\f\r ]+").expect("link pattern"));

#[derive(Default, Deserialize)]
#[serde(default)]
struct ListResponse {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    data: Vec<Post>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Post {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    text: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    created_at: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    entities: Entities,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Entities {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    urls: Vec<PostLink>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PostLink {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    expanded_url: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    unwound_url: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    title: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    description: String,
}

pub struct XListFetcher {
    bearer_token: String,
    base_url: String,
    client: reqwest::Client,
}

impl XListFetcher {
    pub fn new(bearer_token: impl Into<String>) -> anyhow::Result<Self> {
        Ok(Self {
            bearer_token: bearer_token.into(),
            base_url: X_API_BASE.to_string(),
            client: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()?,
        })
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }
}

#[async_trait]
impl FeedFetcher for XListFetcher {
    async fn fetch_items(&self, list_id: &str) -> anyhow::Result<Vec<FeedItem>> {
        let endpoint = format!(
            "{}/lists/{}/tweets?max_results=100&tweet.fields=created_at%2Centities",
            self.base_url,
            path_escape(list_id)
        );
        let response = self
            .client
            .get(endpoint)
            .bearer_auth(&self.bearer_token)
            .header(header::USER_AGENT, USER_AGENT)
            .send()
            .await
            .with_context(|| format!("fetch X list {list_id:?}"))?;
        let status = response.status().as_u16();
        let body = read_capped(response, MAX_BODY_BYTES)
            .await
            .with_context(|| format!("read X list {list_id:?}"))?;
        if status >= 300 {
            bail!(
                "fetch X list {list_id:?}: status {status}: {}",
                truncate(&body, MAX_ERROR_BYTES)
            );
        }
        let parsed: Option<ListResponse> =
            serde_json::from_slice(&body).with_context(|| format!("parse X list {list_id:?}"))?;
        Ok(parsed
            .unwrap_or_default()
            .data
            .iter()
            .filter_map(article_item)
            .collect())
    }
}

fn target(link: &PostLink) -> &str {
    if link.unwound_url.is_empty() {
        &link.expanded_url
    } else {
        &link.unwound_url
    }
}

fn article_item(post: &Post) -> Option<FeedItem> {
    let link = post
        .entities
        .urls
        .iter()
        .find(|link| is_article_link(target(link)))?;
    let or_post_text = |value: &str| match value.trim() {
        "" => post_text(&post.text),
        trimmed => trimmed.to_string(),
    };
    Some(FeedItem {
        source_url: target(link).to_string(),
        source_outlet: outlet_from_url(target(link)),
        title: or_post_text(&link.title),
        summary: or_post_text(&link.description),
        image_url: String::new(),
        published_at: parse_rfc3339(&post.created_at),
    })
}

fn is_article_link(raw: &str) -> bool {
    let Some(parsed) = GoUrl::parse(raw) else {
        return false;
    };
    if parsed.scheme != "http" && parsed.scheme != "https" {
        return false;
    }
    let host = parsed.host_string().to_lowercase();
    !matches!(
        host.strip_prefix("www.").unwrap_or(&host),
        "" | "x.com" | "twitter.com" | "t.co" | "mobile.twitter.com" | "pic.twitter.com"
    )
}

fn post_text(text: &str) -> String {
    SHORT_LINK
        .replace_all(text, "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn truncate(body: &[u8], limit: usize) -> String {
    if body.len() <= limit {
        return String::from_utf8_lossy(body).into_owned();
    }
    format!("{}\u{2026}", String::from_utf8_lossy(&body[..limit]))
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::{HeaderMap, StatusCode, Uri};
    use axum::routing::get;

    use super::*;

    async fn serve(status: u16, body: &'static str) -> String {
        let router = Router::new().route(
            "/lists/{id}/tweets",
            get(move |headers: HeaderMap, uri: Uri| async move {
                assert_eq!(headers["authorization"], "Bearer token");
                assert_eq!(
                    uri.query(),
                    Some("max_results=100&tweet.fields=created_at%2Centities")
                );
                (StatusCode::from_u16(status).unwrap(), body)
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await });
        format!("http://{address}")
    }

    async fn fetch(base: String) -> anyhow::Result<Vec<FeedItem>> {
        XListFetcher::new("token")
            .unwrap()
            .with_base_url(base)
            .fetch_items("42")
            .await
    }

    #[tokio::test]
    async fn posts_with_outside_links_become_items() {
        let body = r#"{"data":[
            {"id":"1","text":"Look https://t.co/a  now","created_at":"2026-11-11T10:00:00.000Z",
             "entities":{"urls":[
               {"expanded_url":"https://x.com/someone/status/1"},
               {"expanded_url":"https://www.news.test/short","unwound_url":"https://www.news.test/story"},
               {"expanded_url":"https://other.test/second"}]}},
            {"id":"2","text":"No link"},
            {"id":"3","text":"t","entities":{"urls":[{"expanded_url":"https://t.co/x"}]}}
        ]}"#;
        let items = fetch(serve(200, body).await).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source_url, "https://www.news.test/story");
        assert_eq!(items[0].source_outlet, "news.test");
        assert_eq!(items[0].title, "Look now");
        assert_eq!(items[0].summary, "Look now");
        assert!(items[0].published_at.is_some());
    }

    #[tokio::test]
    async fn failures_quote_a_short_body() {
        let long: &'static str = Box::leak("x".repeat(300).into_boxed_str());
        let error = fetch(serve(403, long).await).await.unwrap_err().to_string();
        assert_eq!(
            error,
            format!(
                "fetch X list \"42\": status 403: {}\u{2026}",
                "x".repeat(200)
            )
        );
    }
}
