use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::domain::{Deal, DealError, DealInput, LIST_LIMIT, validate_key};

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

const CLOCK_SKEW_MINUTES: i64 = 5;

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Stored(Deal),
    Stale(Deal),
    Full,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Saved {
    Stored(Deal),
    Stale(Deal),
}

#[async_trait]
pub trait DealStore: Send + Sync {
    async fn list(&self, owner: Uuid, limit: i64) -> anyhow::Result<Vec<Deal>>;
    async fn save(
        &self,
        owner: Uuid,
        key: &str,
        input: &DealInput,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Outcome>;
    async fn delete(&self, owner: Uuid, key: &str) -> anyhow::Result<bool>;
}

pub struct Service {
    store: Arc<dyn DealStore>,
    now: Clock,
}

impl Service {
    pub fn new(store: Arc<dyn DealStore>) -> Self {
        Self {
            store,
            now: Arc::new(Utc::now),
        }
    }

    pub fn with_clock(mut self, now: Clock) -> Self {
        self.now = now;
        self
    }

    pub async fn list(&self, owner: Uuid) -> Result<Vec<Deal>, DealError> {
        Ok(self.store.list(owner, LIST_LIMIT).await?)
    }

    pub async fn save(
        &self,
        owner: Uuid,
        key: &str,
        mut input: DealInput,
    ) -> Result<Saved, DealError> {
        validate_key(key)?;
        input.validate()?;
        let now = (self.now)();
        input.updated_at = input
            .updated_at
            .min(now + Duration::minutes(CLOCK_SKEW_MINUTES));
        match self.store.save(owner, key, &input, now).await? {
            Outcome::Stored(deal) => Ok(Saved::Stored(deal)),
            Outcome::Stale(deal) => Ok(Saved::Stale(deal)),
            Outcome::Full => Err(DealError::TooMany),
        }
    }

    pub async fn delete(&self, owner: Uuid, key: &str) -> Result<(), DealError> {
        validate_key(key)?;
        self.store.delete(owner, key).await?;
        Ok(())
    }
}
