use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::domain::{
    CensusArea, CrimeAgency, FloodZone, LayerPoint, Market, MarketError, PlaceEntry, Point,
    RegionSeries, RegionTrend, RentTrend,
};

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[async_trait]
pub trait RentSource: Send + Sync {
    async fn metro_rents(&self) -> anyhow::Result<RegionSeries>;
}

#[async_trait]
pub trait SeriesSource: Send + Sync {
    async fn series(&self, market: Market) -> Vec<Point>;
}

#[async_trait]
pub trait RentTrender: Send + Sync {
    async fn rent_trend(&self, market: Market, months: i64) -> Result<RentTrend, MarketError>;
    async fn region_trend(&self, place: &str, months: i64) -> Result<RegionTrend, MarketError>;
}

#[async_trait]
pub trait FloodSource: Send + Sync {
    async fn zones(
        &self,
        west: f64,
        south: f64,
        east: f64,
        north: f64,
    ) -> anyhow::Result<Vec<FloodZone>>;
}

#[async_trait]
pub trait CrimeSource: Send + Sync {
    async fn agencies(&self) -> anyhow::Result<Vec<CrimeAgency>>;
    async fn rate(&self, agency: &CrimeAgency) -> anyhow::Result<Option<f64>>;
}

pub trait SchoolDirectory: Send + Sync {
    fn school_points(&self) -> &[LayerPoint];
}

pub trait CensusDirectory: Send + Sync {
    fn census_areas(&self) -> &[CensusArea];
}

pub trait PlaceDirectory: Send + Sync {
    fn places(&self) -> &[PlaceEntry];
}
