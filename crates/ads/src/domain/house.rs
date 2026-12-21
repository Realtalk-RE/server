use chrono::{DateTime, Days, NaiveDate, Utc};
use uuid::Uuid;

use super::{AdError, AdText, clean_ad_text, clean_text};

pub const MAX_HOUSE_ADS: i64 = 50;
pub const STATS_WINDOWS_DAYS: [u64; 3] = [7, 30, 90];

const MAX_SPONSOR_LENGTH: usize = 40;
const MAX_IMAGE_LENGTH: usize = 120;
const IMAGE_FOLDER: &str = "/ads/";
const IMAGE_TYPES: [&str; 3] = ["png", "jpg", "webp"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Feed,
    ShortTerm,
}

impl Placement {
    pub fn parse(value: &str) -> Result<Self, AdError> {
        match value {
            "feed" => Ok(Self::Feed),
            "short_term" => Ok(Self::ShortTerm),
            _ => Err(AdError::InvalidAd(
                "placement must be feed or short_term".into(),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Feed => "feed",
            Self::ShortTerm => "short_term",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HouseStatus {
    Active,
    Paused,
}

impl HouseStatus {
    pub fn parse(value: &str) -> Result<Self, AdError> {
        match value {
            "active" => Ok(Self::Active),
            "paused" => Ok(Self::Paused),
            _ => Err(AdError::InvalidStatus(
                "ads can only be active or paused".into(),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HouseAdInput {
    pub sponsor: String,
    pub headline: String,
    pub body: String,
    pub cta: String,
    pub url: String,
    pub image: String,
    pub placements: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HouseAdContent {
    pub sponsor: String,
    pub headline: String,
    pub body: String,
    pub cta: String,
    pub url: String,
    pub image: String,
    pub placements: Vec<Placement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HouseAd {
    pub id: Uuid,
    pub content: HouseAdContent,
    pub status: HouseStatus,
    pub created_at: DateTime<Utc>,
    pub views: i64,
    pub clicks: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayStats {
    pub day: NaiveDate,
    pub views: i64,
    pub clicks: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HouseReport {
    pub window_days: u64,
    pub ads: Vec<HouseAd>,
    pub days: Vec<DayStats>,
}

pub(crate) fn validate_house_ad(input: &HouseAdInput) -> Result<HouseAdContent, AdError> {
    let text = clean_ad_text(&AdText {
        headline: &input.headline,
        body: &input.body,
        cta: &input.cta,
        url: &input.url,
    })?;
    let sponsor = clean_text("advertiser", &input.sponsor, MAX_SPONSOR_LENGTH)?;
    let image = input.image.trim().to_string();
    if !is_ad_image(&image) {
        return Err(AdError::InvalidAd("choose one of the ad pictures".into()));
    }
    let mut placements = Vec::new();
    for value in &input.placements {
        let placement = Placement::parse(value)?;
        if !placements.contains(&placement) {
            placements.push(placement);
        }
    }
    if placements.is_empty() {
        return Err(AdError::InvalidAd("choose where the ad shows".into()));
    }
    Ok(HouseAdContent {
        sponsor,
        headline: text.headline,
        body: text.body,
        cta: text.cta,
        url: text.url,
        image,
        placements,
    })
}

fn is_ad_image(value: &str) -> bool {
    value.len() <= MAX_IMAGE_LENGTH
        && value
            .strip_prefix(IMAGE_FOLDER)
            .and_then(|file| file.split_once('.'))
            .is_some_and(|(name, extension)| {
                !name.is_empty()
                    && name.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
                    && IMAGE_TYPES.contains(&extension)
            })
}

pub(crate) fn validate_window(days: u64) -> Result<u64, AdError> {
    STATS_WINDOWS_DAYS
        .contains(&days)
        .then_some(days)
        .ok_or_else(|| AdError::InvalidAd("days must be 7, 30 or 90".into()))
}

pub(crate) fn first_day(today: NaiveDate, window_days: u64) -> NaiveDate {
    today
        .checked_sub_days(Days::new(window_days.saturating_sub(1)))
        .unwrap_or(today)
}

pub(crate) fn fill_missing_days(
    first: NaiveDate,
    last: NaiveDate,
    found: &[DayStats],
) -> Vec<DayStats> {
    first
        .iter_days()
        .take_while(|day| *day <= last)
        .map(|day| {
            found
                .iter()
                .find(|stats| stats.day == day)
                .copied()
                .unwrap_or(DayStats {
                    day,
                    views: 0,
                    clicks: 0,
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> HouseAdInput {
        HouseAdInput {
            sponsor: " Better Guests ".into(),
            headline: "Know who’s booking your rental".into(),
            body: "See each guest’s score.".into(),
            cta: "Get early access".into(),
            url: "https://www.better-guests.com".into(),
            image: "/ads/better-guests-request.webp".into(),
            placements: vec!["feed".into(), "short_term".into(), "feed".into()],
        }
    }

    #[test]
    fn cleans_a_good_ad() {
        let content = validate_house_ad(&input()).unwrap();
        assert_eq!(content.sponsor, "Better Guests");
        assert_eq!(content.placements, [Placement::Feed, Placement::ShortTerm]);
    }

    #[test]
    fn rejects_bad_ads() {
        type Edit = fn(&mut HouseAdInput);
        let cases: [(&str, Edit); 10] = [
            ("no advertiser", |ad| ad.sponsor = " ".into()),
            ("long headline", |ad| ad.headline = "a".repeat(61)),
            ("http link", |ad| ad.url = "http://example.com".into()),
            ("script link", |ad| ad.url = "javascript:alert(1)".into()),
            ("outside picture", |ad| {
                ad.image = "https://example.com/a.png".into()
            }),
            ("parent folder", |ad| ad.image = "/ads/../a.png".into()),
            ("wrong type", |ad| ad.image = "/ads/a.svg".into()),
            ("two extensions", |ad| ad.image = "/ads/a.png.webp".into()),
            ("no placement", |ad| ad.placements.clear()),
            ("unknown placement", |ad| {
                ad.placements = vec!["sidebar".into()]
            }),
        ];
        for (name, edit) in cases {
            let mut ad = input();
            edit(&mut ad);
            assert!(
                matches!(validate_house_ad(&ad), Err(AdError::InvalidAd(_))),
                "{name}"
            );
        }
    }

    #[test]
    fn a_window_has_one_entry_per_day() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let first = first_day(today, 7);
        let busy = DayStats {
            day: today,
            views: 9,
            clicks: 2,
        };
        let days = fill_missing_days(first, today, &[busy]);
        assert_eq!(days.len(), 7);
        assert_eq!(days[0].day, NaiveDate::from_ymd_opt(2026, 12, 15).unwrap());
        assert_eq!((days[0].views, days[6]), (0, busy));
        assert!(validate_window(8).is_err());
    }
}
