use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use tokio::sync::Mutex;

use super::{Clock, RentSource, RentTrender, SeriesSource};
use crate::domain::{
    Market, MarketError, Point, RegionSeries, RegionTrend, RentTrend, clamp_months, last_points,
    region_for,
};

const RENT_TTL: TimeDelta = TimeDelta::hours(12);
const RETRY_AFTER: TimeDelta = TimeDelta::minutes(10);

#[derive(Default)]
struct Cache {
    rents: Arc<RegionSeries>,
    fetched_at: Option<DateTime<Utc>>,
    failed_at: Option<DateTime<Utc>>,
}

pub struct MarketService {
    source: Arc<dyn RentSource>,
    now: Clock,
    cache: Mutex<Cache>,
}

impl MarketService {
    pub fn new(source: Arc<dyn RentSource>) -> Self {
        Self {
            source,
            now: Arc::new(Utc::now),
            cache: Mutex::default(),
        }
    }

    pub fn with_clock(mut self, now: Clock) -> Self {
        self.now = now;
        self
    }

    pub async fn warm(&self) {
        self.load().await;
    }

    async fn load(&self) -> Arc<RegionSeries> {
        let mut cache = self.cache.lock().await;
        let now = (self.now)();
        let fresh = cache
            .fetched_at
            .is_some_and(|at| now.signed_duration_since(at) < RENT_TTL);
        let backing_off = cache
            .failed_at
            .is_some_and(|at| now.signed_duration_since(at) < RETRY_AFTER);
        if fresh || backing_off {
            return cache.rents.clone();
        }
        match self.source.metro_rents().await {
            Ok(rents) => {
                cache.rents = Arc::new(rents);
                cache.fetched_at = Some(now);
                cache.failed_at = None;
            }
            Err(error) => {
                cache.failed_at = Some(now);
                tracing::error!(error = %format!("zillow: {error:#}"), "Download market rents");
            }
        }
        cache.rents.clone()
    }
}

#[async_trait]
impl RentTrender for MarketService {
    async fn rent_trend(&self, market: Market, months: i64) -> Result<RentTrend, MarketError> {
        let rents = self.load().await;
        let series = rents.get(market.region).map_or(&[][..], Vec::as_slice);
        let points = last_points(series, clamp_months(months) as usize + 1);
        if points.len() < 2 {
            return Err(MarketError::NoData);
        }
        Ok(RentTrend {
            market,
            points: points.to_vec(),
        })
    }

    async fn region_trend(&self, place: &str, months: i64) -> Result<RegionTrend, MarketError> {
        let rents = self.load().await;
        if rents.is_empty() {
            return Err(MarketError::NoData);
        }
        let region = region_for(&rents, place).ok_or(MarketError::UnknownMarket)?;
        let series = rents.get(region).map_or(&[][..], Vec::as_slice);
        let points = last_points(series, clamp_months(months) as usize + 1);
        if points.len() < 2 {
            return Err(MarketError::NoData);
        }
        Ok(RegionTrend {
            region: region.to_string(),
            points: points.to_vec(),
        })
    }
}

#[async_trait]
impl SeriesSource for MarketService {
    async fn series(&self, market: Market) -> Vec<Point> {
        self.load()
            .await
            .get(market.region)
            .cloned()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use chrono::TimeZone;

    use super::*;

    #[derive(Default)]
    struct FakeSource {
        calls: AtomicUsize,
        down: AtomicBool,
    }

    #[async_trait]
    impl RentSource for FakeSource {
        async fn metro_rents(&self) -> anyhow::Result<RegionSeries> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            anyhow::ensure!(!self.down.load(Ordering::SeqCst), "down");
            let points = [2050.0, 2040.0, 2030.0]
                .into_iter()
                .zip(7..)
                .map(|(value, month)| Point {
                    month: Utc.with_ymd_and_hms(2026, month, 1, 0, 0, 0).unwrap(),
                    value,
                })
                .collect();
            Ok(RegionSeries::from([("Austin, TX".to_string(), points)]))
        }
    }

    fn austin() -> Market {
        crate::domain::find_market("AUS").unwrap()
    }

    #[tokio::test]
    async fn rent_trend_caches_and_backs_off() {
        let source = Arc::new(FakeSource::default());
        let now = Arc::new(StdMutex::new(
            Utc.with_ymd_and_hms(2026, 11, 12, 0, 0, 0).unwrap(),
        ));
        let clock = now.clone();
        let service =
            MarketService::new(source.clone()).with_clock(Arc::new(move || *clock.lock().unwrap()));

        assert_eq!(
            service.rent_trend(austin(), 1).await.unwrap().points.len(),
            3
        );
        service.rent_trend(austin(), 12).await.unwrap();
        assert_eq!(source.calls.load(Ordering::SeqCst), 1);

        *now.lock().unwrap() += RENT_TTL + TimeDelta::minutes(1);
        source.down.store(true, Ordering::SeqCst);
        service.rent_trend(austin(), 12).await.unwrap();
        service.rent_trend(austin(), 12).await.unwrap();
        assert_eq!(source.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn region_trend_finds_any_metro() {
        let service = MarketService::new(Arc::new(FakeSource::default()));
        let trend = service.region_trend("austin, tx", 12).await.unwrap();
        assert_eq!(trend.region, "Austin, TX");
        assert_eq!(trend.points.len(), 3);
        assert!(matches!(
            service.region_trend("Boise, ID", 12).await,
            Err(MarketError::UnknownMarket)
        ));
    }

    #[tokio::test]
    async fn rent_trend_without_data() {
        let source = Arc::new(FakeSource::default());
        source.down.store(true, Ordering::SeqCst);
        let service = MarketService::new(source);
        assert!(matches!(
            service.rent_trend(austin(), 12).await,
            Err(MarketError::NoData)
        ));
    }
}
