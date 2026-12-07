use async_trait::async_trait;
use rt_core::db;
use sqlx::PgPool;
use uuid::Uuid;

use crate::application::{DigestRecipients, PreferenceStore};

pub struct PostgresPreferenceStore {
    pool: PgPool,
}

impl PostgresPreferenceStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn read_article_emails(&self, account_id: Uuid) -> Result<bool, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        let on: Option<bool> = sqlx::query_scalar(
            "SELECT article_emails FROM app.notification_preferences WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(on.unwrap_or(false))
    }

    async fn save_article_emails(
        &self,
        account_id: Uuid,
        clerk_user_id: &str,
        on: bool,
    ) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        sqlx::query(
            "INSERT INTO app.notification_preferences (account_id, clerk_user_id, article_emails)
             VALUES ($1, $2, $3)
             ON CONFLICT (account_id) DO UPDATE
             SET article_emails = EXCLUDED.article_emails,
                 clerk_user_id = EXCLUDED.clerk_user_id,
                 updated_at = now()",
        )
        .bind(account_id)
        .bind(clerk_user_id)
        .bind(on)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    async fn list_recipients(&self) -> Result<Vec<String>, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, Uuid::nil()).await?;
        sqlx::query("SELECT set_config('app.digest_run', 'on', true)")
            .execute(&mut *tx)
            .await?;
        let recipients = sqlx::query_scalar(
            "SELECT clerk_user_id FROM app.notification_preferences WHERE article_emails ORDER BY account_id",
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(recipients)
    }
}

#[async_trait]
impl PreferenceStore for PostgresPreferenceStore {
    async fn article_emails(&self, account_id: Uuid) -> anyhow::Result<bool> {
        self.read_article_emails(account_id)
            .await
            .map_err(|error| anyhow::anyhow!("read article email preference: {error}"))
    }

    async fn set_article_emails(
        &self,
        account_id: Uuid,
        clerk_user_id: &str,
        on: bool,
    ) -> anyhow::Result<()> {
        self.save_article_emails(account_id, clerk_user_id, on)
            .await
            .map_err(|error| anyhow::anyhow!("save article email preference: {error}"))
    }
}

#[async_trait]
impl DigestRecipients for PostgresPreferenceStore {
    async fn article_email_recipients(&self) -> anyhow::Result<Vec<String>> {
        self.list_recipients()
            .await
            .map_err(|error| anyhow::anyhow!("list article email recipients: {error}"))
    }
}
