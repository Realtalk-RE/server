use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::domain::{
    Error, MAX_SQUAD_ROWS, Pro, Search, SearchResult, Squad, Status, validate_pro, validate_search,
};

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;
pub type IdGenerator = Arc<dyn Fn() -> Uuid + Send + Sync>;

#[async_trait]
pub trait Store: Send + Sync {
    async fn pro(&self, actor: Uuid) -> Result<Option<Pro>, Error>;
    async fn save_pro(&self, actor: Uuid, pro: &Pro, now: DateTime<Utc>) -> Result<(), Error>;
    async fn remove_pro(&self, actor: Uuid) -> Result<(), Error>;
    async fn search(&self, actor: Uuid, search: &Search) -> Result<Vec<SearchResult>, Error>;
    async fn squad(&self, actor: Uuid, limit: i64) -> Result<Squad, Error>;
    async fn invite(
        &self,
        actor: Uuid,
        id: Uuid,
        pro_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), Error>;
    async fn respond(
        &self,
        actor: Uuid,
        invite_id: Uuid,
        status: Status,
        now: DateTime<Utc>,
    ) -> Result<(), Error>;
    async fn remove_invite(&self, actor: Uuid, invite_id: Uuid) -> Result<(), Error>;
}

pub struct SquadService {
    store: Arc<dyn Store>,
    pub(crate) now: Clock,
    pub(crate) new_id: IdGenerator,
}

impl SquadService {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self {
            store,
            now: Arc::new(Utc::now),
            new_id: Arc::new(Uuid::new_v4),
        }
    }

    pub async fn me(&self, actor: Uuid) -> Result<Option<Pro>, Error> {
        self.store.pro(actor).await
    }

    pub async fn save_me(&self, actor: Uuid, pro: Pro) -> Result<Option<Pro>, Error> {
        let pro = validate_pro(Pro { id: actor, ..pro })?;
        self.store.save_pro(actor, &pro, (self.now)()).await?;
        self.store.pro(actor).await
    }

    pub async fn remove_me(&self, actor: Uuid) -> Result<Option<Pro>, Error> {
        self.store.remove_pro(actor).await?;
        Ok(None)
    }

    pub async fn search(&self, actor: Uuid, search: Search) -> Result<Vec<SearchResult>, Error> {
        let search = validate_search(search)?;
        self.store.search(actor, &search).await
    }

    pub async fn squad(&self, actor: Uuid) -> Result<Squad, Error> {
        self.store.squad(actor, MAX_SQUAD_ROWS).await
    }

    pub async fn invite(&self, actor: Uuid, pro_id: Uuid) -> Result<Squad, Error> {
        if pro_id == actor {
            return Err(Error::Invalid("you can't invite yourself"));
        }
        self.store
            .invite(actor, (self.new_id)(), pro_id, (self.now)())
            .await?;
        self.squad(actor).await
    }

    pub async fn accept(&self, actor: Uuid, invite_id: Uuid) -> Result<Squad, Error> {
        self.store
            .respond(actor, invite_id, Status::Accepted, (self.now)())
            .await?;
        self.squad(actor).await
    }

    pub async fn decline(&self, actor: Uuid, invite_id: Uuid) -> Result<Squad, Error> {
        self.store
            .respond(actor, invite_id, Status::Declined, (self.now)())
            .await?;
        self.squad(actor).await
    }

    pub async fn remove(&self, actor: Uuid, invite_id: Uuid) -> Result<Squad, Error> {
        self.store.remove_invite(actor, invite_id).await?;
        self.squad(actor).await
    }
}
