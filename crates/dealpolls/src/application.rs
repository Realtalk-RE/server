use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::domain::{
    Answer, Error, NewPoll, Poll, PollRecord, clean_reason, market_filter, page_limit,
    validate_new_poll,
};

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;
pub type IdGenerator = Arc<dyn Fn() -> Uuid + Send + Sync>;

#[async_trait]
pub trait Store: Send + Sync {
    async fn list(
        &self,
        viewer: Option<Uuid>,
        market: &str,
        limit: i64,
    ) -> Result<Vec<Poll>, Error>;
    async fn get(&self, viewer: Option<Uuid>, id: Uuid) -> Result<Poll, Error>;
    async fn create(&self, record: &PollRecord) -> Result<(), Error>;
    async fn delete(&self, actor: Uuid, id: Uuid) -> Result<(), Error>;
    async fn vote(
        &self,
        actor: Uuid,
        id: Uuid,
        answer: Answer,
        at: DateTime<Utc>,
    ) -> Result<(), Error>;
    async fn unvote(&self, actor: Uuid, id: Uuid, at: DateTime<Utc>) -> Result<(), Error>;
    async fn set_reason(
        &self,
        actor: Uuid,
        id: Uuid,
        text: &str,
        at: DateTime<Utc>,
    ) -> Result<(), Error>;
}

pub struct Service {
    store: Arc<dyn Store>,
    pub(crate) now: Clock,
    pub(crate) new_id: IdGenerator,
}

impl Service {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self {
            store,
            now: Arc::new(Utc::now),
            new_id: Arc::new(Uuid::new_v4),
        }
    }

    pub fn now(&self) -> DateTime<Utc> {
        (self.now)()
    }

    pub async fn list(
        &self,
        viewer: Option<Uuid>,
        market: &str,
        limit: i64,
    ) -> Result<Vec<Poll>, Error> {
        let market = market_filter(market)?;
        self.store.list(viewer, &market, page_limit(limit)).await
    }

    pub async fn get(&self, viewer: Option<Uuid>, id: Uuid) -> Result<Poll, Error> {
        self.store.get(viewer, id).await
    }

    pub async fn create(&self, actor: Uuid, input: NewPoll) -> Result<Poll, Error> {
        let record = self.build_record(actor, input)?;
        self.store.create(&record).await?;
        self.store.get(Some(actor), record.id).await
    }

    pub async fn delete(&self, actor: Uuid, id: Uuid) -> Result<(), Error> {
        self.store.delete(actor, id).await
    }

    pub async fn vote(&self, actor: Uuid, id: Uuid, answer: &str) -> Result<Poll, Error> {
        let answer = Answer::parse_input(answer)?;
        self.store.vote(actor, id, answer, self.now()).await?;
        self.store.get(Some(actor), id).await
    }

    pub async fn unvote(&self, actor: Uuid, id: Uuid) -> Result<Poll, Error> {
        self.store.unvote(actor, id, self.now()).await?;
        self.store.get(Some(actor), id).await
    }

    pub async fn set_reason(&self, actor: Uuid, id: Uuid, text: &str) -> Result<Poll, Error> {
        let text = clean_reason(text)?;
        self.store.set_reason(actor, id, &text, self.now()).await?;
        self.store.get(Some(actor), id).await
    }

    fn build_record(&self, actor: Uuid, input: NewPoll) -> Result<PollRecord, Error> {
        let input = validate_new_poll(input)?;
        let now = self.now();
        Ok(PollRecord {
            id: (self.new_id)(),
            author_id: actor,
            market: input.market,
            prompt: input.prompt,
            property: input.property,
            created: now,
            closes: now + Duration::days(input.days),
        })
    }
}
