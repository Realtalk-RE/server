use std::sync::Arc;

use anyhow::Context;
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use rand::TryRng;
use rand::rngs::SysRng;
use uuid::Uuid;

use crate::domain::{
    Error, Manager, NewManager, NewReview, NewSharedDeal, PriceLine, PriceReport, SharedDeal,
    ZipSummary, is_share_token, shared_deal_ttl, sort_by_service_order, validate_manager,
    validate_market, validate_price_report, validate_review, validate_shared_deal, validate_zip,
};

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;
pub type IdGenerator = Arc<dyn Fn() -> Uuid + Send + Sync>;
pub type TokenGenerator = Arc<dyn Fn() -> anyhow::Result<String> + Send + Sync>;

#[async_trait]
pub trait Store: Send + Sync {
    async fn list_managers(
        &self,
        viewer: Option<Uuid>,
        market: &str,
    ) -> Result<Vec<Manager>, Error>;
    async fn get_manager(&self, viewer: Option<Uuid>, id: Uuid) -> Result<Manager, Error>;
    async fn create_manager(
        &self,
        actor: Uuid,
        id: Uuid,
        input: &NewManager,
        at: DateTime<Utc>,
    ) -> Result<(), Error>;
    async fn save_review(
        &self,
        actor: Uuid,
        manager_id: Uuid,
        input: &NewReview,
        at: DateTime<Utc>,
    ) -> Result<(), Error>;
    async fn delete_review(&self, actor: Uuid, manager_id: Uuid) -> Result<(), Error>;

    async fn price_zips(&self) -> Result<Vec<ZipSummary>, Error>;
    async fn price_summary(&self, zip: &str) -> Result<Vec<PriceLine>, Error>;
    async fn create_price_report(&self, report: &PriceReport) -> Result<(), Error>;
    async fn delete_price_report(&self, actor: Uuid, id: Uuid) -> Result<(), Error>;

    async fn create_shared_deal(&self, deal: &SharedDeal) -> Result<(), Error>;
    async fn get_shared_deal(&self, token: &str) -> Result<SharedDeal, Error>;
    async fn delete_shared_deal(&self, actor: Uuid, token: &str) -> Result<(), Error>;
}

pub struct Service {
    store: Arc<dyn Store>,
    pub(crate) now: Clock,
    pub(crate) new_id: IdGenerator,
    pub(crate) new_token: TokenGenerator,
}

fn random_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 16];
    SysRng
        .try_fill_bytes(&mut bytes)
        .context("generate share token")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Service {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self {
            store,
            now: Arc::new(Utc::now),
            new_id: Arc::new(Uuid::new_v4),
            new_token: Arc::new(random_token),
        }
    }

    pub async fn managers(
        &self,
        viewer: Option<Uuid>,
        market: &str,
    ) -> Result<Vec<Manager>, Error> {
        let market = validate_market(market)?;
        self.store.list_managers(viewer, &market).await
    }

    pub async fn add_manager(&self, actor: Uuid, input: NewManager) -> Result<Manager, Error> {
        let input = validate_manager(input)?;
        let id = (self.new_id)();
        self.store
            .create_manager(actor, id, &input, (self.now)())
            .await?;
        self.store.get_manager(Some(actor), id).await
    }

    pub async fn review(
        &self,
        actor: Uuid,
        manager_id: Uuid,
        input: NewReview,
    ) -> Result<Manager, Error> {
        let input = validate_review(input)?;
        self.store
            .save_review(actor, manager_id, &input, (self.now)())
            .await?;
        self.store.get_manager(Some(actor), manager_id).await
    }

    pub async fn delete_review(&self, actor: Uuid, manager_id: Uuid) -> Result<Manager, Error> {
        self.store.delete_review(actor, manager_id).await?;
        self.store.get_manager(Some(actor), manager_id).await
    }

    pub async fn price_zips(&self) -> Result<Vec<ZipSummary>, Error> {
        self.store.price_zips().await
    }

    pub async fn prices(&self, zip: &str) -> Result<Vec<PriceLine>, Error> {
        let zip = validate_zip(zip)?;
        let mut lines = self.store.price_summary(zip).await?;
        sort_by_service_order(&mut lines);
        Ok(lines)
    }

    pub async fn report_price(
        &self,
        actor: Uuid,
        zip: &str,
        service_id: &str,
        amount: i64,
        paid_on: &str,
    ) -> Result<Uuid, Error> {
        let now = (self.now)();
        let (zip, service_id, paid_on) =
            validate_price_report(zip, service_id, amount, paid_on, now)?;
        let report = PriceReport {
            id: (self.new_id)(),
            author: actor,
            zip: zip.to_string(),
            service: service_id.to_string(),
            amount,
            paid_on,
            created: now,
        };
        self.store.create_price_report(&report).await?;
        Ok(report.id)
    }

    pub async fn delete_price_report(&self, actor: Uuid, id: &str) -> Result<(), Error> {
        let id = Uuid::parse_str(id).map_err(|_| Error::NotFound)?;
        self.store.delete_price_report(actor, id).await
    }

    pub async fn share_deal(&self, actor: Uuid, input: NewSharedDeal) -> Result<SharedDeal, Error> {
        let input = validate_shared_deal(input)?;
        let token = (self.new_token)()?;
        let now = (self.now)();
        let deal = SharedDeal {
            id: (self.new_id)(),
            token,
            author_id: actor,
            sender_name: input.sender_name,
            phone: input.phone,
            image: input.image,
            image_alt: input.image_alt,
            statement: input.statement,
            breakdown: input.breakdown,
            caption: input.caption,
            created_at: now,
            expires_at: now + shared_deal_ttl(),
        };
        self.store.create_shared_deal(&deal).await?;
        Ok(deal)
    }

    pub async fn shared_deal(&self, token: &str) -> Result<SharedDeal, Error> {
        if !is_share_token(token) {
            return Err(Error::NotFound);
        }
        let deal = self.store.get_shared_deal(token).await?;
        if (self.now)() >= deal.expires_at {
            return Err(Error::NotFound);
        }
        Ok(deal)
    }

    pub async fn unshare_deal(&self, actor: Uuid, token: &str) -> Result<(), Error> {
        if !is_share_token(token) {
            return Err(Error::NotFound);
        }
        self.store.delete_shared_deal(actor, token).await
    }
}
