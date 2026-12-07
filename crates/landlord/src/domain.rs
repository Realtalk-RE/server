mod image_url;
mod rules;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use uuid::Uuid;

pub use rules::{
    is_share_token, validate_manager, validate_market, validate_price_report, validate_review,
    validate_shared_deal, validate_zip,
};

pub const MARKETS: [&str; 5] = ["PHX", "AUS", "DFW", "IND", "LAS"];
pub const MIN_REPORTS: i32 = 3;

pub fn shared_deal_ttl() -> Duration {
    Duration::days(30)
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Ratings {
    pub pays_on_time: f64,
    pub no_surprise_fees: f64,
    pub answers_fast: f64,
    pub good_tenants: f64,
}

impl Ratings {
    pub fn overall(&self) -> f64 {
        (self.pays_on_time + self.no_surprise_fees + self.answers_fast + self.good_tenants) / 4.0
    }
}

#[derive(Debug, Clone)]
pub struct Review {
    pub author_id: Uuid,
    pub handle: String,
    pub avatar_url: String,
    pub ratings: Ratings,
    pub doors: i64,
    pub months: i64,
    pub late_months: i64,
    pub body: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct Manager {
    pub id: Uuid,
    pub market: String,
    pub name: String,
    pub area: String,
    pub fees: String,
    pub reviews: i64,
    pub ratings: Ratings,
    pub months: i64,
    pub late_months: i64,
    pub featured: Option<Review>,
    pub mine: Option<Review>,
}

#[derive(Debug, Clone, Default)]
pub struct NewManager {
    pub market: String,
    pub name: String,
    pub area: String,
    pub fees: String,
}

#[derive(Debug, Clone, Default)]
pub struct NewReview {
    pub pays_on_time: i64,
    pub no_surprise_fees: i64,
    pub answers_fast: i64,
    pub good_tenants: i64,
    pub doors: i64,
    pub months: i64,
    pub late_months: i64,
    pub body: String,
}

#[derive(Debug, Clone, Copy)]
pub struct PricedService {
    pub id: &'static str,
    pub label: &'static str,
}

const fn priced(id: &'static str, label: &'static str) -> PricedService {
    PricedService { id, label }
}

pub const SERVICES: [PricedService; 9] = [
    priced("tenant-screening", "Tenant screening"),
    priced("landlord-insurance", "Landlord insurance, yearly"),
    priced("plumber-visit", "Plumber visit"),
    priced("electrician-visit", "Electrician visit"),
    priced("hvac-service", "HVAC service"),
    priced("turnover-clean", "Turnover clean"),
    priced("rekey", "Rekey"),
    priced("lease-up-fee", "Lease-up fee"),
    priced("eviction-filing", "Eviction filing"),
];

pub fn service_label(id: &str) -> &'static str {
    SERVICES
        .iter()
        .find(|service| service.id == id)
        .map_or("", |service| service.label)
}

pub fn sort_by_service_order(lines: &mut [PriceLine]) {
    lines.sort_by_key(|line| {
        SERVICES
            .iter()
            .position(|service| service.id == line.service)
            .unwrap_or(0)
    });
}

#[derive(Debug, Clone, Default)]
pub struct PriceLine {
    pub service: String,
    pub median: i64,
    pub low: i64,
    pub high: i64,
    pub reports: i64,
    pub latest: Option<NaiveDate>,
}

#[derive(Debug, Clone)]
pub struct ZipSummary {
    pub zip: String,
    pub services: i64,
}

#[derive(Debug, Clone)]
pub struct PriceReport {
    pub id: Uuid,
    pub author: Uuid,
    pub zip: String,
    pub service: String,
    pub amount: i64,
    pub paid_on: NaiveDate,
    pub created: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct SharedDeal {
    pub id: Uuid,
    pub token: String,
    pub author_id: Uuid,
    pub sender_name: String,
    pub phone: String,
    pub image: String,
    pub image_alt: String,
    pub statement: String,
    pub breakdown: Vec<Line>,
    pub caption: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct NewSharedDeal {
    pub sender_name: String,
    pub phone: String,
    pub image: String,
    pub image_alt: String,
    pub statement: String,
    pub breakdown: Vec<Line>,
    pub caption: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found")]
    NotFound,
    #[error("that company is already listed in this market")]
    Duplicate,
    #[error("pick a handle first")]
    ProfileMissing,
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0:#}")]
    Store(#[from] anyhow::Error),
}
