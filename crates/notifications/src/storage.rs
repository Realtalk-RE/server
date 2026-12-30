pub(crate) mod reminders;

use async_trait::async_trait;
use rt_core::db;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::application::{DigestRecipients, PreferenceStore};
use crate::domain::{PreferenceChange, Preferences};

fn preferences_of(row: &PgRow) -> Result<Preferences, sqlx::Error> {
    Ok(Preferences {
        article_emails: row.try_get("article_emails")?,
        reminder_emails: row.try_get("reminder_emails")?,
    })
}

pub struct PostgresPreferenceStore {
    pool: PgPool,
}

impl PostgresPreferenceStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn read_preferences(&self, account_id: Uuid) -> Result<Preferences, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        let row = sqlx::query(
            "SELECT article_emails, reminder_emails
             FROM app.notification_preferences WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        row.as_ref()
            .map_or_else(|| Ok(Preferences::default()), preferences_of)
    }

    async fn save_preferences(
        &self,
        account_id: Uuid,
        clerk_user_id: &str,
        change: PreferenceChange,
    ) -> Result<Preferences, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        let row = sqlx::query(
            "INSERT INTO app.notification_preferences AS p
                 (account_id, clerk_user_id, article_emails, reminder_emails)
             VALUES ($1, $2, COALESCE($3, false), COALESCE($4, true))
             ON CONFLICT (account_id) DO UPDATE
             SET article_emails = COALESCE($3, p.article_emails),
                 reminder_emails = COALESCE($4, p.reminder_emails),
                 clerk_user_id = EXCLUDED.clerk_user_id,
                 updated_at = now()
             RETURNING article_emails, reminder_emails",
        )
        .bind(account_id)
        .bind(clerk_user_id)
        .bind(change.article_emails)
        .bind(change.reminder_emails)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        preferences_of(&row)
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
    async fn preferences(&self, account_id: Uuid) -> anyhow::Result<Preferences> {
        self.read_preferences(account_id)
            .await
            .map_err(|error| anyhow::anyhow!("read notification preferences: {error}"))
    }

    async fn change_preferences(
        &self,
        account_id: Uuid,
        clerk_user_id: &str,
        change: PreferenceChange,
    ) -> anyhow::Result<Preferences> {
        self.save_preferences(account_id, clerk_user_id, change)
            .await
            .map_err(|error| anyhow::anyhow!("save notification preferences: {error}"))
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
