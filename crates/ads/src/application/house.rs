use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use crate::domain::house::{
    DayStats, HouseAd, HouseAdContent, HouseAdInput, HouseReport, HouseStatus, Placement,
    fill_missing_days, first_day, validate_house_ad, validate_window,
};
use crate::domain::{AdError, EventKind};

#[async_trait]
pub trait HouseStore: Send + Sync {
    async fn ads(&self, actor: Uuid, since: NaiveDate) -> Result<Vec<HouseAd>, AdError>;
    async fn days(&self, actor: Uuid, since: NaiveDate) -> Result<Vec<DayStats>, AdError>;
    async fn create(&self, actor: Uuid, ad: &HouseAd) -> Result<bool, AdError>;
    async fn edit(
        &self,
        actor: Uuid,
        ad_id: Uuid,
        content: &HouseAdContent,
        at: DateTime<Utc>,
    ) -> Result<bool, AdError>;
    async fn set_status(
        &self,
        actor: Uuid,
        ad_id: Uuid,
        status: HouseStatus,
        at: DateTime<Utc>,
    ) -> Result<bool, AdError>;
    async fn live_ad(&self, placement: Placement) -> Result<Option<HouseAd>, AdError>;
    async fn record(
        &self,
        event_id: Uuid,
        ad_id: Uuid,
        placement: Placement,
        kind: EventKind,
        at: DateTime<Utc>,
    ) -> Result<bool, AdError>;
    async fn url(&self, ad_id: Uuid) -> Result<Option<String>, AdError>;
}

pub struct HouseAdService {
    store: Arc<dyn HouseStore>,
    now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    new_id: Box<dyn Fn() -> Uuid + Send + Sync>,
}

fn found(changed: bool) -> Result<(), AdError> {
    changed.then_some(()).ok_or(AdError::NotFound)
}

impl HouseAdService {
    pub fn new(store: Arc<dyn HouseStore>) -> Self {
        Self {
            store,
            now: Box::new(Utc::now),
            new_id: Box::new(Uuid::new_v4),
        }
    }

    pub async fn report(&self, actor: Uuid, window_days: u64) -> Result<HouseReport, AdError> {
        let window_days = validate_window(window_days)?;
        let today = (self.now)().date_naive();
        let since = first_day(today, window_days);
        let ads = self.store.ads(actor, since).await?;
        let counted = self.store.days(actor, since).await?;
        Ok(HouseReport {
            window_days,
            ads,
            days: fill_missing_days(since, today, &counted),
        })
    }

    pub async fn create(&self, actor: Uuid, input: &HouseAdInput) -> Result<HouseAd, AdError> {
        let ad = HouseAd {
            id: (self.new_id)(),
            content: validate_house_ad(input)?,
            status: HouseStatus::Paused,
            created_at: (self.now)(),
            views: 0,
            clicks: 0,
        };
        if !self.store.create(actor, &ad).await? {
            return Err(AdError::TooManyAds);
        }
        Ok(ad)
    }

    pub async fn edit(
        &self,
        actor: Uuid,
        ad_id: Uuid,
        input: &HouseAdInput,
    ) -> Result<(), AdError> {
        let content = validate_house_ad(input)?;
        found(
            self.store
                .edit(actor, ad_id, &content, (self.now)())
                .await?,
        )
    }

    pub async fn set_status(&self, actor: Uuid, ad_id: Uuid, status: &str) -> Result<(), AdError> {
        let status = HouseStatus::parse(status)?;
        found(
            self.store
                .set_status(actor, ad_id, status, (self.now)())
                .await?,
        )
    }

    pub async fn live(&self, placement: Placement) -> Result<Option<HouseAd>, AdError> {
        self.store.live_ad(placement).await
    }

    pub async fn destination(&self, ad_id: Uuid) -> Result<String, AdError> {
        self.store.url(ad_id).await?.ok_or(AdError::NotFound)
    }

    pub async fn record(
        &self,
        ad_id: Uuid,
        placement: &str,
        kind: EventKind,
    ) -> Result<(), AdError> {
        let placement = Placement::parse(placement)?;
        found(
            self.store
                .record((self.new_id)(), ad_id, placement, kind, (self.now)())
                .await?,
        )
    }
}
