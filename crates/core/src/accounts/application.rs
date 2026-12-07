use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;

use super::domain::{Account, Person, deterministic_id};

#[async_trait]
pub trait PersonDirectory: Send + Sync {
    async fn person(&self, clerk_user_id: &str) -> anyhow::Result<Person>;
}

#[async_trait]
pub trait EmailDirectory: Send + Sync {
    async fn verified_emails(&self, clerk_user_id: &str) -> anyhow::Result<Vec<String>>;
}

#[async_trait]
pub trait AccountStore: Send + Sync {
    async fn ensure(&self, account: &Account) -> anyhow::Result<()>;
}

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("clerk user ID is required")]
    InvalidClerkUserId,
    #[error(transparent)]
    Store(#[from] anyhow::Error),
}

pub struct AccountService {
    store: Arc<dyn AccountStore>,
}

impl AccountService {
    pub fn new(store: Arc<dyn AccountStore>) -> Self {
        Self { store }
    }

    pub async fn ensure_account(&self, clerk_user_id: &str) -> Result<Uuid, AccountError> {
        let id = deterministic_id(clerk_user_id).ok_or(AccountError::InvalidClerkUserId)?;
        self.store
            .ensure(&Account {
                id,
                clerk_user_id: clerk_user_id.to_string(),
            })
            .await?;
        Ok(id)
    }
}
