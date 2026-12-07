use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::domain::{Error, Item, MAX_ITEMS, validate_item, validate_listing_id};

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[async_trait]
pub trait Store: Send + Sync {
    async fn list(&self, actor: Uuid) -> Result<Vec<Item>, Error>;
    async fn save(&self, actor: Uuid, item: &Item, limit: i64) -> Result<(), Error>;
    async fn remove(&self, actor: Uuid, listing_id: &str) -> Result<(), Error>;
}

pub struct WishlistService {
    store: Arc<dyn Store>,
    pub(crate) now: Clock,
}

impl WishlistService {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self {
            store,
            now: Arc::new(Utc::now),
        }
    }

    pub async fn list(&self, actor: Uuid) -> Result<Vec<Item>, Error> {
        self.store.list(actor).await
    }

    pub async fn save(&self, actor: Uuid, item: Item) -> Result<Vec<Item>, Error> {
        let mut item = validate_item(item)?;
        item.saved_at = (self.now)();
        self.store.save(actor, &item, MAX_ITEMS).await?;
        self.store.list(actor).await
    }

    pub async fn remove(&self, actor: Uuid, listing_id: &str) -> Result<Vec<Item>, Error> {
        let listing_id = validate_listing_id(listing_id)?;
        self.store.remove(actor, &listing_id).await?;
        self.store.list(actor).await
    }
}
