use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::domain::{Answer, Error, Scope, Tallies, with_national_total};

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[async_trait]
pub trait Store: Send + Sync {
    async fn tallies(&self, viewer: Option<Uuid>) -> Result<Tallies, Error>;
    async fn vote(
        &self,
        actor: Uuid,
        scope: Scope,
        answer: Answer,
        at: DateTime<Utc>,
    ) -> Result<(), Error>;
    async fn unvote(&self, actor: Uuid, scope: Scope) -> Result<(), Error>;
}

pub struct IndexVoteService {
    store: Arc<dyn Store>,
    now: Clock,
}

impl IndexVoteService {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self {
            store,
            now: Arc::new(Utc::now),
        }
    }

    pub async fn tallies(&self, viewer: Option<Uuid>) -> Result<Tallies, Error> {
        Ok(with_national_total(&self.store.tallies(viewer).await?))
    }

    pub async fn vote(&self, actor: Uuid, scope: &str, answer: &str) -> Result<Tallies, Error> {
        let scope = Scope::parse_input(scope)?;
        let answer = Answer::parse_input(answer)?;
        self.store.vote(actor, scope, answer, (self.now)()).await?;
        self.tallies(Some(actor)).await
    }

    pub async fn unvote(&self, actor: Uuid, scope: &str) -> Result<Tallies, Error> {
        let scope = Scope::parse_input(scope)?;
        self.store.unvote(actor, scope).await?;
        self.tallies(Some(actor)).await
    }
}
