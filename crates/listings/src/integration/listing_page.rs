use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use reqwest::{Url, header, redirect};
use serde_json::Value;

use super::client;
use crate::application::ports::ListingPageReader;
use crate::domain::PageFacts;
use crate::domain::images::{check_image_url, is_listing_page_host};
use crate::domain::links::zillow_property_type;
use crate::domain::url as go_url;

const LISTING_PAGE_MAX_BYTES: usize = 4 << 20;
const LISTING_PAGE_TIMEOUT: Duration = Duration::from_secs(6);
const LISTING_PAGE_MAX_REDIRECTS: usize = 3;
const LISTING_PAGE_USER_AGENT: &str =
    "Mozilla/5.0 (compatible; RealTalkBot/1.0; +https://realtalk.app)";
const NOT_OFFERED: &str = "the listing page offers no details";
const NESTED_JSON_MAX_DEPTH: usize = 4;

static META_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<meta[\t\n\f\r ][^>]*>").expect("meta tag pattern"));
static META_ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)([a-z:_-]+)[\t\n\f\r ]*=[\t\n\f\r ]*("([^"]*)"|'([^']*)')"#)
        .expect("meta attribute pattern")
});
static NEXT_DATA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<script[^>]*id=["']__NEXT_DATA__["'][^>]*>(.*?)</script>"#)
        .expect("next data pattern")
});
static DESCRIBED_PRICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$([0-9][0-9,]*)").expect("price pattern"));
static DESCRIBED_BEDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)([0-9]+) beds?\b").expect("beds pattern"));
static DESCRIBED_BATHS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)([0-9]+(?:\.[0-9]+)?) baths?\b").expect("baths pattern"));
static DESCRIBED_AREA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)([0-9][0-9,]*) (?:square feet|sq\.? ?ft)").expect("area pattern")
});
static DESCRIBED_TYPE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(single family|multi[- ]family|condo|townhouse|manufactured)\b")
        .expect("type pattern")
});

pub struct PageReader {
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

impl PageReader {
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

impl Default for PageReader {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl ListingPageReader for PageReader {
    async fn read_page(&self, listing_url: &str) -> anyhow::Result<PageFacts> {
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
        let facts = page_facts(&String::from_utf8_lossy(&page));
        anyhow::ensure!(facts != PageFacts::default(), NOT_OFFERED);
        Ok(facts)
    }
}

fn page_facts(page: &str) -> PageFacts {
    let metas = meta_tags(page);
    let meta = |names: &[&str]| {
        metas
            .iter()
            .find(|(name, _)| names.contains(&name.as_str()))
            .map_or("", |(_, content)| content.as_str())
    };
    let image = meta(&["og:image", "og:image:secure_url", "twitter:image"]).trim();
    let mut facts = embedded_property(page).unwrap_or_default();
    facts.image_url = if check_image_url(image).is_ok() {
        image.to_string()
    } else {
        String::new()
    };
    let described = described_facts(meta(&["description", "og:description"]));
    if facts.price == 0 {
        facts.price = described.price;
    }
    if facts.bedrooms == 0 {
        facts.bedrooms = described.bedrooms;
    }
    if facts.bathrooms == 0.0 {
        facts.bathrooms = described.bathrooms;
    }
    if facts.square_feet == 0 {
        facts.square_feet = described.square_feet;
    }
    if facts.property_type.is_empty() {
        facts.property_type = described.property_type;
    }
    facts
}

fn meta_tags(page: &str) -> Vec<(String, String)> {
    META_TAG
        .find_iter(page)
        .map(|tag| {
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
            (name, attribute("content").to_string())
        })
        .collect()
}

fn embedded_property(page: &str) -> Option<PageFacts> {
    let script = NEXT_DATA.captures(page)?.get(1)?.as_str();
    let data: Value = serde_json::from_str(script.trim()).ok()?;
    let property = find_property(&data, 0)?;
    let number = |key: &str| property.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let whole = |key: &str| number(key).round() as i64;
    let price = match whole("price") {
        0 => whole("listPrice"),
        price => price,
    };
    Some(PageFacts {
        price,
        bedrooms: whole("bedrooms"),
        bathrooms: number("bathrooms"),
        square_feet: whole("livingArea"),
        property_type: zillow_property_type(
            property
                .get("homeType")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ),
        ..PageFacts::default()
    })
}

fn find_property(value: &Value, nested_json: usize) -> Option<Value> {
    match value {
        Value::Object(fields) => {
            if fields.contains_key("homeType")
                && (fields.contains_key("price") || fields.contains_key("listPrice"))
            {
                return Some(value.clone());
            }
            fields
                .values()
                .find_map(|child| find_property(child, nested_json))
        }
        Value::Array(items) => items
            .iter()
            .find_map(|child| find_property(child, nested_json)),
        Value::String(text) if nested_json < NESTED_JSON_MAX_DEPTH && text.starts_with('{') => {
            let parsed: Value = serde_json::from_str(text).ok()?;
            find_property(&parsed, nested_json + 1)
        }
        _ => None,
    }
}

fn described_facts(description: &str) -> PageFacts {
    let captured = |pattern: &Regex| {
        pattern
            .captures(description)
            .and_then(|found| found.get(1))
            .map_or(String::new(), |found| found.as_str().replace(',', ""))
    };
    PageFacts {
        price: captured(&DESCRIBED_PRICE).parse().unwrap_or(0),
        bedrooms: captured(&DESCRIBED_BEDS).parse().unwrap_or(0),
        bathrooms: captured(&DESCRIBED_BATHS).parse().unwrap_or(0.0),
        square_feet: captured(&DESCRIBED_AREA).parse().unwrap_or(0),
        property_type: zillow_property_type(&captured(&DESCRIBED_TYPE)),
        ..PageFacts::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHOTO: &str = "https://photos.zillowstatic.com/a.jpg";

    fn next_data(json: &str) -> String {
        format!(r#"<script id="__NEXT_DATA__" type="application/json">{json}</script>"#)
    }

    #[test]
    fn reads_the_listing_page_photo() {
        for (page, want) in [
            (
                r#"<head><meta property="og:image" content="https://photos.zillowstatic.com/a.jpg"></head>"#,
                PHOTO,
            ),
            (
                r#"<meta content="https://photos.zillowstatic.com/a.jpg" property="og:image"/>"#,
                PHOTO,
            ),
            (
                "<meta property='og:image' content='https://photos.zillowstatic.com/a.jpg?x=1&amp;y=2'>",
                "https://photos.zillowstatic.com/a.jpg?x=1&y=2",
            ),
            (r#"<meta name="description" content="nice home">"#, ""),
        ] {
            assert_eq!(page_facts(page).image_url, want, "{page}");
        }
    }

    #[test]
    fn reads_the_home_from_zillow_page_data() {
        let cache = serde_json::json!({
            "ForSaleShopperPlatformFullRenderQuery{\"zpid\":1}": {
                "property": {
                    "zpid": 1,
                    "price": 415000,
                    "bedrooms": 3,
                    "bathrooms": 2.5,
                    "livingArea": 1584,
                    "homeType": "SINGLE_FAMILY",
                    "nearbyHomes": [{"price": 1, "homeType": "CONDO"}]
                }
            }
        })
        .to_string();
        let data = serde_json::json!({
            "props": {"pageProps": {"componentProps": {"gdpClientCache": cache}}}
        })
        .to_string();
        let page = format!(
            r#"<meta property="og:image" content="{PHOTO}">{}"#,
            next_data(&data)
        );
        assert_eq!(
            page_facts(&page),
            PageFacts {
                image_url: PHOTO.to_string(),
                price: 415_000,
                bedrooms: 3,
                bathrooms: 2.5,
                square_feet: 1584,
                property_type: "Single Family".to_string(),
            }
        );
    }

    #[test]
    fn falls_back_to_the_page_description() {
        let page = r#"<meta name="description" content="Zillow has 23 photos of this $415,000 3 beds, 2 baths, 1,584 Square Feet single family home located at 1234 E Main St, Mesa, AZ 85201 built in 1999.">"#;
        assert_eq!(
            page_facts(page),
            PageFacts {
                price: 415_000,
                bedrooms: 3,
                bathrooms: 2.0,
                square_feet: 1584,
                property_type: "Single Family".to_string(),
                ..PageFacts::default()
            }
        );
    }

    #[test]
    fn page_data_wins_over_the_description() {
        let data = r#"{"props":{"property":{"price":500000,"homeType":"CONDO","bedrooms":2}}}"#;
        let page = format!(
            r#"<meta name="description" content="$415,000 3 beds, 2 baths, 1,584 Square Feet">{}"#,
            next_data(data)
        );
        let facts = page_facts(&page);
        assert_eq!(
            (
                facts.price,
                facts.bedrooms,
                facts.bathrooms,
                facts.square_feet
            ),
            (500_000, 2, 2.0, 1584)
        );
        assert_eq!(facts.property_type, "Condo");
    }

    #[test]
    fn a_page_without_details_reads_as_empty() {
        assert_eq!(page_facts("<html>blocked</html>"), PageFacts::default());
        assert_eq!(page_facts(&next_data("not json")), PageFacts::default());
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
        let error = PageReader::new()
            .read_page("https://127.0.0.1:1/x")
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), NOT_OFFERED);
    }
}
