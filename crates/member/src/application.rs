use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;

use crate::domain::{Answers, Error, validate};

#[async_trait]
pub trait Store: Send + Sync {
    async fn read(&self, actor: Uuid) -> Result<Answers, Error>;
    async fn write(&self, actor: Uuid, answers: &Answers) -> Result<(), Error>;
}

pub struct MemberService {
    store: Arc<dyn Store>,
}

impl MemberService {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self { store }
    }

    pub async fn answers(&self, actor: Uuid) -> Result<Answers, Error> {
        self.store.read(actor).await
    }

    pub async fn save(&self, actor: Uuid, answers: Answers) -> Result<Answers, Error> {
        let answers = validate(answers)?;
        self.store.write(actor, &answers).await?;
        Ok(answers)
    }
}
