pub mod bbox;
pub mod geography;
pub mod images;
pub mod links;
pub mod url;
pub mod validation;

use chrono::{DateTime, Utc};
use uuid::Uuid;

pub const SEARCH_RADIUS_MILES: f64 = 2.8;
pub const DEFAULT_LIMIT: i64 = 50;
pub const MAX_LIMIT: i64 = 100;
pub const MAX_PHOTOS: usize = 10;
pub const MARKET_REACH_MILES: f64 = 60.0;
pub const LOOKUP_QUERY_MAX_BYTES: usize = 2048;

pub const PROPERTY_TYPES: [&str; 6] = [
    "Single Family",
    "Condo",
    "Townhouse",
    "Manufactured",
    "Multi-Family",
    "Land",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Market {
    pub code: &'static str,
    pub name: &'static str,
    pub latitude: f64,
    pub longitude: f64,
}

const fn market(code: &'static str, name: &'static str, latitude: f64, longitude: f64) -> Market {
    Market {
        code,
        name,
        latitude,
        longitude,
    }
}

pub const MARKETS: [Market; 5] = [
    market("AUS", "Austin", 30.2672, -97.7431),
    market("DFW", "Dallas–Fort Worth", 32.7767, -96.7970),
    market("IND", "Indianapolis", 39.7684, -86.1581),
    market("LAS", "Las Vegas", 36.1699, -115.1398),
    market("PHX", "Phoenix", 33.4152, -111.8315),
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Unspecified,
    Member,
    RentCast,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Unspecified => "",
            Source::Member => "member",
            Source::RentCast => "rentcast",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Poster {
    pub name: String,
    pub handle: String,
    pub avatar_url: String,
    pub verified: bool,
    pub meta: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listing {
    pub id: String,
    pub source: Source,
    pub market: String,
    pub title: String,
    pub address: String,
    pub city: String,
    pub state: String,
    pub zip_code: String,
    pub latitude: f64,
    pub longitude: f64,
    pub price: i64,
    pub original_price: i64,
    pub bedrooms: i64,
    pub bathrooms: f64,
    pub square_feet: i64,
    pub lot_square_feet: i64,
    pub property_type: String,
    pub units: i64,
    pub listed_at: Option<DateTime<Utc>>,
    pub rent_estimate: i64,
    pub listing_url: String,
    pub listing_site: String,
    pub image_url: String,
    pub photo_urls: Vec<String>,
    pub posted_by: Poster,
}

impl Listing {
    pub fn days_listed(&self, now: DateTime<Utc>) -> i64 {
        match self.listed_at {
            Some(listed_at) if now >= listed_at => (now - listed_at).num_days(),
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewListing {
    pub market: String,
    pub title: String,
    pub address: String,
    pub city: String,
    pub state: String,
    pub zip_code: String,
    pub latitude: f64,
    pub longitude: f64,
    pub price: i64,
    pub original_price: i64,
    pub bedrooms: i64,
    pub bathrooms: f64,
    pub square_feet: i64,
    pub property_type: String,
    pub units: i64,
    pub rent_estimate: i64,
    pub listing_url: String,
    pub image_url: String,
    pub photo_urls: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PageFacts {
    pub image_url: String,
    pub price: i64,
    pub bedrooms: i64,
    pub bathrooms: f64,
    pub square_feet: i64,
    pub property_type: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PropertyDraft {
    pub market: String,
    pub title: String,
    pub address: String,
    pub city: String,
    pub state: String,
    pub zip_code: String,
    pub latitude: f64,
    pub longitude: f64,
    pub price: i64,
    pub bedrooms: i64,
    pub bathrooms: f64,
    pub square_feet: i64,
    pub property_type: String,
    pub units: i64,
    pub rent_estimate: i64,
    pub listing_url: String,
    pub listing_site: String,
    pub image_url: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Place {
    pub address: String,
    pub title: String,
    pub city: String,
    pub state: String,
    pub zip_code: String,
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone)]
pub struct ListingRecord {
    pub id: Uuid,
    pub author_id: Uuid,
    pub listing: NewListing,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum ListingError {
    #[error("unknown market")]
    UnknownMarket,
    #[error("listing not found")]
    NotFound,
    #[error("pick a handle before posting a listing")]
    ProfileMissing,
    #[error("{0}")]
    Invalid(String),
    #[error("address lookup is not available right now")]
    LookupUnavailable,
    #[error("photo uploads are not available right now")]
    PhotosUnavailable,
    #[error("{0:#}")]
    Other(anyhow::Error),
}

impl From<anyhow::Error> for ListingError {
    fn from(error: anyhow::Error) -> Self {
        ListingError::Other(error)
    }
}

pub fn invalid(message: impl Into<String>) -> ListingError {
    ListingError::Invalid(message.into())
}

pub fn upper(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            let mut mapped = c.to_uppercase();
            match (mapped.next(), mapped.next()) {
                (Some(single), None) => single,
                _ => c,
            }
        })
        .collect()
}

pub fn parse_code(value: &str) -> Result<Market, ListingError> {
    let code = upper(value.trim());
    MARKETS
        .into_iter()
        .find(|market| market.code == code)
        .ok_or(ListingError::UnknownMarket)
}

pub fn clamp_limit(limit: i64) -> i64 {
    match limit {
        ..=0 => DEFAULT_LIMIT,
        _ => limit.min(MAX_LIMIT),
    }
}

pub fn first_non_empty(values: &[&str]) -> String {
    values
        .iter()
        .map(|value| value.trim())
        .find(|value| !value.is_empty())
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    #[test]
    fn counts_days_listed() {
        let now = DateTime::parse_from_rfc3339("2026-11-15T00:00:00Z")
            .unwrap()
            .to_utc();
        let listing = Listing {
            listed_at: Some(now - TimeDelta::days(14)),
            ..Listing::default()
        };
        assert_eq!(listing.days_listed(now), 14);
        assert_eq!(Listing::default().days_listed(now), 0);
    }

    #[test]
    fn clamps_limits() {
        assert_eq!(clamp_limit(-1), DEFAULT_LIMIT);
        assert_eq!(clamp_limit(7), 7);
        assert_eq!(clamp_limit(i64::MAX), MAX_LIMIT);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotlinkedPhoto {
    pub id: uuid::Uuid,
    pub image_url: String,
}
