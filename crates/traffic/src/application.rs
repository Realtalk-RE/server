use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use rt_core::accounts::Viewer;

use crate::domain::{Error, PageStats, WINDOW_DAYS, site_path, visitor_id};

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[async_trait]
pub trait Store: Send + Sync {
    async fn record(&self, path: &str, visitor: &str, at: DateTime<Utc>) -> Result<(), Error>;
    async fn summary(&self, since: DateTime<Utc>) -> Result<Vec<PageStats>, Error>;
}

#[async_trait]
pub trait Admins: Send + Sync {
    async fn allowed(&self, viewer: &Viewer) -> bool;
}

pub struct TrafficService {
    store: Arc<dyn Store>,
    admins: Arc<dyn Admins>,
    pub(crate) now: Clock,
}

impl TrafficService {
    pub fn new(store: Arc<dyn Store>, admins: Arc<dyn Admins>) -> Self {
        Self {
            store,
            admins,
            now: Arc::new(Utc::now),
        }
    }

    pub async fn record(&self, viewer: &Viewer, path: &str, client_key: &str) -> Result<(), Error> {
        let Some(path) = site_path(path) else {
            return Ok(());
        };
        let visitor = visitor_id(viewer.user_id(), client_key)?;
        self.store.record(&path, &visitor, (self.now)()).await
    }

    pub async fn summary(&self, viewer: &Viewer) -> Result<Vec<PageStats>, Error> {
        if !self.admins.allowed(viewer).await {
            return Err(Error::Forbidden);
        }
        let since = (self.now)() - Duration::days(WINDOW_DAYS);
        self.store.summary(since).await
    }
}
