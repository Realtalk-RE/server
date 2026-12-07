use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use reqwest::{Url, header, redirect};

use super::client;
use crate::application::ports::ImageFinder;
use crate::domain::images::{check_image_url, is_listing_page_host};
use crate::domain::url as go_url;

const LISTING_PAGE_MAX_BYTES: usize = 1 << 20;
const LISTING_PAGE_TIMEOUT: Duration = Duration::from_secs(6);
const LISTING_PAGE_MAX_REDIRECTS: usize = 3;
const LISTING_PAGE_USER_AGENT: &str =
    "Mozilla/5.0 (compatible; RealTalkBot/1.0; +https://realtalk.app)";
const NOT_OFFERED: &str = "the listing page offers no photo";

static META_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<meta[\t\n\f\r ][^>]*>").expect("meta tag pattern"));
static META_ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)([a-z:_-]+)[\t\n\f\r ]*=[\t\n\f\r ]*("([^"]*)"|'([^']*)')"#)
        .expect("meta attribute pattern")
});

pub struct PageImageFinder {
    client: reqwest::Client,
}

fn may_follow(requests_so_far: usize, next: &Url) -> bool {
    requests_so_far < LISTING_PAGE_MAX_REDIRECTS
        && next.scheme() == "https"
        && next.host_str().is_some_and(is_listing_page_host)
}

fn listing_page(raw: &str) -> Option<Url> {
    let parsed = go_url::parse(raw)?;
    let url = Url::parse(raw).ok()?;
    let allowed = parsed.scheme == "https"
        && is_listing_page_host(&parsed.hostname)
        && url.scheme() == "https"
        && url.host_str().is_some_and(is_listing_page_host);
    allowed.then_some(url)
}

impl PageImageFinder {
    pub fn new() -> Self {
        let policy = redirect::Policy::custom(|attempt| {
            if may_follow(attempt.previous().len(), attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        });
        Self {
            client: client::build(client::builder(LISTING_PAGE_TIMEOUT).redirect(policy)),
        }
    }
}

impl Default for PageImageFinder {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl ImageFinder for PageImageFinder {
    async fn find_image(&self, listing_url: &str) -> anyhow::Result<String> {
        let Some(url) = listing_page(listing_url) else {
            anyhow::bail!(NOT_OFFERED);
        };
        let response = self
            .client
            .get(url)
            .header(header::USER_AGENT, LISTING_PAGE_USER_AGENT)
            .header(header::ACCEPT, "text/html")
            .send()
            .await?;
        anyhow::ensure!(response.status() == reqwest::StatusCode::OK, NOT_OFFERED);
        let page = client::read_limited(response, LISTING_PAGE_MAX_BYTES).await?;
        let image = social_image(&String::from_utf8_lossy(&page));
        anyhow::ensure!(check_image_url(&image).is_ok(), NOT_OFFERED);
        Ok(image)
    }
}

fn social_image(page: &str) -> String {
    for tag in META_TAG.find_iter(page) {
        let attributes: HashMap<String, String> = META_ATTRIBUTE
            .captures_iter(tag.as_str())
            .map(|found| {
                let value = found
                    .get(3)
                    .or_else(|| found.get(4))
                    .map_or("", |value| value.as_str());
                (
                    found[1].to_lowercase(),
                    htmlize::unescape(value).into_owned(),
                )
            })
            .collect();
        let attribute = |name: &str| attributes.get(name).map_or("", String::as_str);
        let name = format!("{}{}", attribute("property"), attribute("name")).to_lowercase();
        if matches!(
            name.as_str(),
            "og:image" | "og:image:secure_url" | "twitter:image"
        ) {
            return attribute("content").trim().to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_listing_page_photo() {
        for (page, want) in [
            (
                r#"<head><meta property="og:image" content="https://photos.zillowstatic.com/a.jpg"></head>"#,
                "https://photos.zillowstatic.com/a.jpg",
            ),
            (
                r#"<meta content="https://photos.zillowstatic.com/a.jpg" property="og:image"/>"#,
                "https://photos.zillowstatic.com/a.jpg",
            ),
            (
                "<meta property='og:image' content='https://photos.zillowstatic.com/a.jpg?x=1&amp;y=2'>",
                "https://photos.zillowstatic.com/a.jpg?x=1&y=2",
            ),
            (r#"<meta name="description" content="nice home">"#, ""),
        ] {
            assert_eq!(social_image(page), want, "{page}");
        }
    }

    #[test]
    fn only_listing_sites_are_fetched() {
        assert!(listing_page("https://www.zillow.com/homedetails/1").is_some());
        assert!(listing_page("https://redfin.com/AZ/x").is_some());
        for raw in [
            "http://www.zillow.com/x",
            "https://zillow.com.evil.example.com/x",
            "https://evilzillow.com/x",
            "https://127.0.0.1/x",
            "https://[::1]/x",
            "https://localhost/x",
            "https://169.254.169.254/latest",
            "https://zillow.com@127.0.0.1/x",
            "https://127.0.0.1\\@zillow.com/x",
            "https://127.0.0.1#@zillow.com",
            "https://127.0.0.1?@zillow.com",
            "https:zillow.com/x",
            "file:///etc/passwd",
        ] {
            assert!(listing_page(raw).is_none(), "{raw}");
        }
    }

    #[test]
    fn redirects_stay_on_https_listing_sites_and_are_limited() {
        let url = |raw: &str| Url::parse(raw).unwrap();
        assert!(may_follow(1, &url("https://www.zillow.com/a")));
        assert!(may_follow(2, &url("https://www.realtor.com/a")));
        assert!(!may_follow(3, &url("https://www.zillow.com/a")));
        assert!(!may_follow(1, &url("http://www.zillow.com/a")));
        assert!(!may_follow(1, &url("https://169.254.169.254/")));
        assert!(!may_follow(1, &url("https://zillow.com.evil.example.com/")));
    }

    #[tokio::test]
    async fn refuses_other_hosts_without_a_request() {
        let error = PageImageFinder::new()
            .find_image("https://127.0.0.1:1/x")
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), NOT_OFFERED);
    }
}
