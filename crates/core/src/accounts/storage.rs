use async_trait::async_trait;
use sqlx::PgPool;

use super::application::AccountStore;
use super::domain::Account;
use crate::db;

pub struct PostgresAccountStore {
    pool: PgPool,
}

impl PostgresAccountStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl AccountStore for PostgresAccountStore {
    async fn ensure(&self, account: &Account) -> anyhow::Result<()> {
        let mut tx = db::user_tx(&self.pool, account.id).await?;
        sqlx::query(
            "INSERT INTO app.accounts (id, clerk_user_id) VALUES ($1, NULLIF($2, '')) ON CONFLICT (id) DO NOTHING",
        )
        .bind(account.id)
        .bind(&account.clerk_user_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
