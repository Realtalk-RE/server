use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use rt_market::{Clock, find_market};
use uuid::Uuid;

pub use rt_market::SeriesSource as ValueSeries;

use crate::domain::{
    Input, Location, MAX_TOWN_HOMES, PortfolioError, Property, PublicDoor, PublicTown,
    SOURCE_MEMBER, Summary, TownVisibility, public_door_limit, summarize,
};

pub type IdGenerator = Arc<dyn Fn() -> Uuid + Send + Sync>;

#[async_trait]
pub trait PortfolioStore: Send + Sync {
    async fn list(&self, owner: Uuid) -> anyhow::Result<Vec<Property>>;
    async fn create(&self, owner: Uuid, property: &Property) -> anyhow::Result<()>;
    async fn update(&self, owner: Uuid, property: &Property) -> anyhow::Result<bool>;
    async fn delete(&self, owner: Uuid, id: Uuid) -> anyhow::Result<bool>;
    async fn set_public(&self, owner: Uuid, id: Uuid, public: bool) -> anyhow::Result<bool>;
    async fn set_location(
        &self,
        owner: Uuid,
        id: Uuid,
        location: Option<Location>,
    ) -> anyhow::Result<bool>;
    async fn town_visibility(&self, owner: Uuid) -> anyhow::Result<Option<TownVisibility>>;
    async fn set_town_visibility(
        &self,
        owner: Uuid,
        visibility: Option<TownVisibility>,
    ) -> anyhow::Result<()>;
    async fn public_town(&self, handle: &str, limit: i64) -> anyhow::Result<Option<PublicTown>>;
    async fn public_by_id(&self, id: Uuid) -> anyhow::Result<Option<PublicDoor>>;
    async fn public_by_handle(&self, handle: &str, limit: i64) -> anyhow::Result<Vec<PublicDoor>>;
}

pub struct Service {
    store: Arc<dyn PortfolioStore>,
    values: Option<Arc<dyn ValueSeries>>,
    now: Clock,
    new_id: IdGenerator,
}

impl Service {
    pub fn new(store: Arc<dyn PortfolioStore>) -> Self {
        Self {
            store,
            values: None,
            now: Arc::new(Utc::now),
            new_id: Arc::new(Uuid::new_v4),
        }
    }

    pub fn with_values(mut self, values: Arc<dyn ValueSeries>) -> Self {
        self.values = Some(values);
        self
    }

    pub fn with_clock(mut self, now: Clock) -> Self {
        self.now = now;
        self
    }

    pub fn with_ids(mut self, new_id: IdGenerator) -> Self {
        self.new_id = new_id;
        self
    }

    pub async fn list(&self, owner: Uuid) -> Result<(Vec<Property>, Summary), PortfolioError> {
        let properties = self.store.list(owner).await?;
        let properties = self.valued_properties(properties).await;
        let summary = summarize(&properties);
        Ok((properties, summary))
    }

    pub async fn add(&self, owner: Uuid, input: Input) -> Result<Property, PortfolioError> {
        let input = input.normalized()?;
        let at = (self.now)();
        let value_as_of = (input.current_value > 0).then(|| at.date_naive());
        let property = Property {
            id: (self.new_id)(),
            input,
            created_at: at,
            updated_at: at,
            value_as_of,
            ..Property::default()
        };
        self.store.create(owner, &property).await?;
        Ok(property)
    }

    pub async fn edit(
        &self,
        owner: Uuid,
        id: Uuid,
        input: Input,
    ) -> Result<Property, PortfolioError> {
        let input = input.normalized()?;
        let at = (self.now)();
        let value_as_of = self.value_as_of(owner, id, input.current_value, at).await?;
        let property = Property {
            id,
            input,
            updated_at: at,
            value_as_of,
            ..Property::default()
        };
        if !self.store.update(owner, &property).await? {
            return Err(PortfolioError::NotFound);
        }
        Ok(property)
    }

    pub async fn remove(&self, owner: Uuid, id: Uuid) -> Result<(), PortfolioError> {
        if !self.store.delete(owner, id).await? {
            return Err(PortfolioError::NotFound);
        }
        Ok(())
    }

    pub async fn set_public(
        &self,
        owner: Uuid,
        id: Uuid,
        public: bool,
    ) -> Result<(), PortfolioError> {
        if !self.store.set_public(owner, id, public).await? {
            return Err(PortfolioError::NotFound);
        }
        Ok(())
    }

    pub async fn set_location(
        &self,
        owner: Uuid,
        id: Uuid,
        location: Option<Location>,
    ) -> Result<(), PortfolioError> {
        if !self.store.set_location(owner, id, location).await? {
            return Err(PortfolioError::NotFound);
        }
        Ok(())
    }

    pub async fn town_visibility(
        &self,
        owner: Uuid,
    ) -> Result<Option<TownVisibility>, PortfolioError> {
        Ok(self.store.town_visibility(owner).await?)
    }

    pub async fn set_town_visibility(
        &self,
        owner: Uuid,
        visibility: Option<TownVisibility>,
    ) -> Result<(), PortfolioError> {
        Ok(self.store.set_town_visibility(owner, visibility).await?)
    }

    pub async fn public_town(&self, handle: &str) -> Result<PublicTown, PortfolioError> {
        self.store
            .public_town(handle, MAX_TOWN_HOMES)
            .await?
            .map(PublicTown::disclosed)
            .ok_or(PortfolioError::NotFound)
    }

    pub async fn public_door(&self, id: Uuid) -> Result<PublicDoor, PortfolioError> {
        let door = self
            .store
            .public_by_id(id)
            .await?
            .ok_or(PortfolioError::NotFound)?;
        Ok(self.valued_door(door).await)
    }

    pub async fn public_doors(
        &self,
        handle: &str,
        limit: Option<i64>,
    ) -> Result<Vec<PublicDoor>, PortfolioError> {
        let doors = self
            .store
            .public_by_handle(handle, public_door_limit(limit))
            .await?;
        let mut valued = Vec::with_capacity(doors.len());
        for door in doors {
            valued.push(self.valued_door(door).await);
        }
        Ok(valued)
    }

    async fn valued_door(&self, door: PublicDoor) -> PublicDoor {
        let handle = door.handle;
        let property = self
            .valued_properties(vec![door.property])
            .await
            .into_iter()
            .next()
            .unwrap_or_default();
        PublicDoor { handle, property }
    }

    async fn value_as_of(
        &self,
        owner: Uuid,
        id: Uuid,
        value: i64,
        at: DateTime<Utc>,
    ) -> anyhow::Result<Option<NaiveDate>> {
        if value <= 0 {
            return Ok(None);
        }
        let existing = self.store.list(owner).await?;
        let unchanged = existing
            .iter()
            .filter(|property| property.id == id && property.input.current_value == value)
            .find_map(|property| property.value_as_of);
        Ok(Some(unchanged.unwrap_or_else(|| at.date_naive())))
    }

    async fn valued_properties(&self, properties: Vec<Property>) -> Vec<Property> {
        let Some(values) = &self.values else {
            return properties;
        };
        let now = (self.now)();
        let mut series = HashMap::new();
        let mut valued = Vec::with_capacity(properties.len());
        for mut property in properties {
            let Some(market) = find_market(&property.input.market) else {
                property.value_source = SOURCE_MEMBER;
                valued.push(property);
                continue;
            };
            if !series.contains_key(market.code) {
                series.insert(market.code, values.series(market).await);
            }
            let points = series.get(market.code).map_or(&[][..], Vec::as_slice);
            valued.push(property.valued(points, now));
        }
        valued
    }
}
