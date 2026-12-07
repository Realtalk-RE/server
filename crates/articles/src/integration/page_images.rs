use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use regex::Regex;
use reqwest::{StatusCode, header};

use super::{USER_AGENT, read_capped};
use crate::application::PageImageFinder;
use crate::domain::GoUrl;

const PAGE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PAGE_BYTES: usize = 512 << 10;
const OG_IMAGE: &str = "og:image";

static META_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<meta[\t\n\f\r ][^>]*>").expect("meta pattern"));
static META_ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)([a-z:_-]+)[\t\n\f\r ]*=[\t\n\f\r ]*(?:"([^"]*)"|'([^']*)')"#)
        .expect("attribute pattern")
});

pub struct OgImageFinder {
    client: reqwest::Client,
}

impl OgImageFinder {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder().timeout(PAGE_TIMEOUT).build()?,
        })
    }
}

#[async_trait]
impl PageImageFinder for OgImageFinder {
    async fn page_image(&self, page_url: &str) -> anyhow::Result<String> {
        let response = self
            .client
            .get(page_url)
            .header(header::USER_AGENT, USER_AGENT)
            .header(header::ACCEPT, "text/html")
            .send()
            .await
            .with_context(|| format!("fetch page {page_url:?}"))?;
        if response.status() != StatusCode::OK {
            bail!(
                "fetch page {page_url:?}: status {}",
                response.status().as_u16()
            );
        }
        let base = GoUrl::parse(response.url().as_str()).unwrap_or_default();
        let page = read_capped(response, MAX_PAGE_BYTES)
            .await
            .with_context(|| format!("read page {page_url:?}"))?;
        Ok(og_image_from_html(&String::from_utf8_lossy(&page), &base))
    }
}

fn og_image_from_html(page: &str, base: &GoUrl) -> String {
    for tag in META_TAG.find_iter(page) {
        let attributes: HashMap<String, String> = META_ATTRIBUTE
            .captures_iter(tag.as_str())
            .map(|captures| {
                let value = captures
                    .get(2)
                    .or_else(|| captures.get(3))
                    .map_or("", |found| found.as_str());
                (
                    captures[1].to_lowercase(),
                    html_escape::decode_html_entities(value).into_owned(),
                )
            })
            .collect();
        let named = |key: &str| {
            attributes
                .get(key)
                .is_some_and(|value| value.eq_ignore_ascii_case(OG_IMAGE))
        };
        if !named("property") && !named("name") {
            continue;
        }
        let content = attributes.get("content").map_or("", |value| value.trim());
        if content.is_empty() {
            continue;
        }
        if let Some(reference) = GoUrl::parse(content) {
            return base.resolve_reference(&reference).to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::StatusCode as ServerStatus;
    use axum::routing::get;

    use super::*;

    fn image(page: &str) -> String {
        let base = GoUrl::parse("https://news.test/2026/story?x=1").unwrap();
        og_image_from_html(page, &base)
    }

    #[test]
    fn og_images_are_read_and_resolved() {
        let cases = [
            (
                r#"<meta property="og:image" content="https://cdn.test/a.jpg?x=1&amp;y=2">"#,
                "https://cdn.test/a.jpg?x=1&y=2",
            ),
            (
                "<META content='/img/b.png' NAME='OG:IMAGE'>",
                "https://news.test/img/b.png",
            ),
            (
                r#"<meta property="og:image" content=" "><meta property="og:image" content="../c.png">"#,
                "https://news.test/c.png",
            ),
            (r#"<meta property="og:title" content="x">"#, ""),
            ("no tags", ""),
        ];
        for (page, expected) in cases {
            assert_eq!(image(page), expected, "{page}");
        }
    }

    #[tokio::test]
    async fn pages_are_fetched_and_failures_reported() {
        let router = Router::new()
            .route(
                "/story",
                get(|| async { r#"<meta property="og:image" content="/photo.jpg">"# }),
            )
            .route("/gone", get(|| async { ServerStatus::GONE }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await });
        let finder = OgImageFinder::new().unwrap();
        let found = finder
            .page_image(&format!("http://{address}/story"))
            .await
            .unwrap();
        assert_eq!(found, format!("http://{address}/photo.jpg"));
        assert!(
            finder
                .page_image(&format!("http://{address}/gone"))
                .await
                .is_err()
        );
    }
}
