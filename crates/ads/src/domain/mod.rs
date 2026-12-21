pub(crate) mod go_url;
pub(crate) mod house;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use go_url::parse_go_url;

pub const PRICE_CENTS_PER_VIEW: i64 = 1;
pub const MAX_PENDING_ADS: i64 = 100;
pub const MAX_ACCOUNT_ADS: i64 = 50;
pub const TOP_UP_AMOUNTS_CENTS: [i64; 4] = [2500, 5000, 10000, 25000];

const MAX_HEADLINE_LENGTH: usize = 60;
const MAX_BODY_LENGTH: usize = 120;
const MAX_CTA_LENGTH: usize = 20;
const MAX_URL_LENGTH: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    News,
    Listings,
    Forums,
}

impl Topic {
    pub fn parse(value: &str) -> Result<Self, AdError> {
        match value.trim().to_lowercase().as_str() {
            "news" => Ok(Self::News),
            "listings" => Ok(Self::Listings),
            "forums" => Ok(Self::Forums),
            _ => Err(AdError::InvalidTopic(
                "topic must be news, listings or forums".into(),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::News => "news",
            Self::Listings => "listings",
            Self::Forums => "forums",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdStatus {
    Pending,
    Active,
    Paused,
    Rejected,
}

impl AdStatus {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Impression,
    Click,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Impression => "impression",
            Self::Click => "click",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ad {
    pub id: Uuid,
    pub account_id: Uuid,
    pub headline: String,
    pub body: String,
    pub cta: String,
    pub url: String,
    pub topic: Topic,
    pub status: AdStatus,
    pub created_at: DateTime<Utc>,
    pub views: i64,
    pub clicks: i64,
}

impl Ad {
    pub fn spent_cents(&self) -> i64 {
        self.views * PRICE_CENTS_PER_VIEW
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewAd {
    pub headline: String,
    pub body: String,
    pub cta: String,
    pub url: String,
    pub topic: String,
}

#[derive(Debug, Clone, Default)]
pub struct Dashboard {
    pub ads: Vec<Ad>,
    pub balance_cents: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum AdError {
    #[error("invalid ad: {0}")]
    InvalidAd(String),
    #[error("invalid top-up: {0}")]
    InvalidTopUp(String),
    #[error("invalid topic: {0}")]
    InvalidTopic(String),
    #[error("invalid status change: {0}")]
    InvalidStatus(String),
    #[error("ad not found")]
    NotFound,
    #[error("too many ads")]
    TooManyAds,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl AdError {
    pub(crate) fn context(self, action: &str) -> Self {
        match self {
            Self::Other(error) => Self::Other(anyhow::anyhow!("{action}: {error}")),
            other => other,
        }
    }
}

pub(crate) struct ValidAd {
    pub headline: String,
    pub body: String,
    pub cta: String,
    pub url: String,
    pub topic: Topic,
}

pub(crate) struct AdText<'a> {
    pub headline: &'a str,
    pub body: &'a str,
    pub cta: &'a str,
    pub url: &'a str,
}

pub(crate) struct CleanAdText {
    pub headline: String,
    pub body: String,
    pub cta: String,
    pub url: String,
}

pub(crate) fn clean_text(name: &str, value: &str, max: usize) -> Result<String, AdError> {
    let value = value.trim();
    let length = value.chars().count();
    if length == 0 || length > max {
        return Err(AdError::InvalidAd(format!(
            "{name} must be 1 to {max} characters"
        )));
    }
    Ok(value.to_string())
}

pub(crate) fn clean_ad_text(input: &AdText<'_>) -> Result<CleanAdText, AdError> {
    let cleaned = CleanAdText {
        headline: clean_text("headline", input.headline, MAX_HEADLINE_LENGTH)?,
        body: clean_text("body", input.body, MAX_BODY_LENGTH)?,
        cta: clean_text("button label", input.cta, MAX_CTA_LENGTH)?,
        url: input.url.trim().to_string(),
    };
    if !is_https_url(&cleaned.url) {
        return Err(AdError::InvalidAd(
            "link must be a full https address".into(),
        ));
    }
    Ok(cleaned)
}

pub(crate) fn validate_ad_input(input: &NewAd) -> Result<ValidAd, AdError> {
    let topic =
        Topic::parse(&input.topic).map_err(|error| AdError::InvalidAd(error.to_string()))?;
    let text = clean_ad_text(&AdText {
        headline: &input.headline,
        body: &input.body,
        cta: &input.cta,
        url: &input.url,
    })?;
    Ok(ValidAd {
        headline: text.headline,
        body: text.body,
        cta: text.cta,
        url: text.url,
        topic,
    })
}

fn is_https_url(value: &str) -> bool {
    value.len() <= MAX_URL_LENGTH
        && parse_go_url(value)
            .is_some_and(|url| url.scheme == "https" && !url.host.is_empty() && !url.has_user)
}

pub(crate) fn validate_top_up_amount(amount_cents: i64) -> Result<(), AdError> {
    if TOP_UP_AMOUNTS_CENTS.contains(&amount_cents) {
        return Ok(());
    }
    Err(AdError::InvalidTopUp(
        "choose one of the offered amounts".into(),
    ))
}

pub(crate) fn host_of(link: &str) -> String {
    parse_go_url(link)
        .map(|url| {
            let host = url.hostname();
            host.strip_prefix("www.").unwrap_or(host).to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> NewAd {
        NewAd {
            headline: "Austin rentals, vetted".into(),
            body: "Every landlord reviewed by members.".into(),
            cta: "See homes".into(),
            url: "https://example.com/austin".into(),
            topic: "listings".into(),
        }
    }

    #[test]
    fn validates_ad_input() {
        type Edit = fn(&mut NewAd);
        let cases: [(&str, Edit, bool); 12] = [
            ("valid", |_| {}, true),
            ("trims", |ad| ad.headline = "  Hello  ".into(), true),
            ("empty headline", |ad| ad.headline = "   ".into(), false),
            ("long headline", |ad| ad.headline = "a".repeat(61), false),
            ("long body", |ad| ad.body = "a".repeat(121), false),
            ("long label", |ad| ad.cta = "a".repeat(21), false),
            ("http", |ad| ad.url = "http://example.com".into(), false),
            ("script", |ad| ad.url = "javascript:alert(1)".into(), false),
            (
                "credentials",
                |ad| ad.url = "https://user:pass@example.com".into(),
                false,
            ),
            ("no host", |ad| ad.url = "https://".into(), false),
            ("unknown topic", |ad| ad.topic = "podcasts".into(), false),
            ("topic case", |ad| ad.topic = "NEWS".into(), true),
        ];
        for (name, edit, valid) in cases {
            let mut ad = input();
            edit(&mut ad);
            match validate_ad_input(&ad) {
                Ok(cleaned) => {
                    assert!(valid, "{name}");
                    assert_eq!(cleaned.headline, cleaned.headline.trim());
                }
                Err(error) => {
                    assert!(!valid, "{name}");
                    assert!(matches!(error, AdError::InvalidAd(_)), "{name}");
                }
            }
        }
    }

    #[test]
    fn messages_match_go() {
        let mut ad = input();
        ad.topic = "x".into();
        assert_eq!(
            validate_ad_input(&ad).err().unwrap().to_string(),
            "invalid ad: invalid topic: topic must be news, listings or forums"
        );
        ad = input();
        ad.headline = "é".repeat(61);
        assert_eq!(
            validate_ad_input(&ad).err().unwrap().to_string(),
            "invalid ad: headline must be 1 to 60 characters"
        );
        ad.headline = "é".repeat(60);
        assert!(validate_ad_input(&ad).is_ok());
    }

    #[test]
    fn spend_follows_views() {
        let ad = Ad {
            id: Uuid::nil(),
            account_id: Uuid::nil(),
            headline: String::new(),
            body: String::new(),
            cta: String::new(),
            url: String::new(),
            topic: Topic::News,
            status: AdStatus::Active,
            created_at: DateTime::default(),
            views: 1500,
            clicks: 12,
        };
        assert_eq!(ad.spent_cents(), 1500);
    }
}
