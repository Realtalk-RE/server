use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::application::reminders::{DueReminders, ReminderStore};
use crate::domain::reminders::{
    DueReminder, EMAIL_RETRY_AFTER, EMAIL_WINDOW, MAX_EMAIL_ATTEMPTS, Reminder, ReminderEmail,
    ReminderInput,
};

const LIST_SQL: &str = "SELECT id, deal_key, title, place, href, remind_at
     FROM app.reminders
     WHERE account_id = $1
     ORDER BY remind_at, id
     LIMIT $2";

const LOCK_SQL: &str = "SELECT pg_advisory_xact_lock(hashtextextended('reminders:' || $1, 0))";

const HAS_ROOM_SQL: &str = "SELECT EXISTS (
         SELECT 1 FROM app.reminders WHERE account_id = $1 AND id = $2
     ) OR (SELECT count(*) FROM app.reminders WHERE account_id = $1) < $3";

const SAVE_SQL: &str = "INSERT INTO app.reminders AS r
         (account_id, id, clerk_user_id, deal_key, title, place, href, remind_at)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
     ON CONFLICT (account_id, id) DO UPDATE
     SET clerk_user_id = EXCLUDED.clerk_user_id,
         deal_key = EXCLUDED.deal_key,
         title = EXCLUDED.title,
         place = EXCLUDED.place,
         href = EXCLUDED.href,
         remind_at = EXCLUDED.remind_at,
         emailed_at = CASE WHEN r.remind_at = EXCLUDED.remind_at THEN r.emailed_at END,
         email_tried_at = CASE WHEN r.remind_at = EXCLUDED.remind_at THEN r.email_tried_at END,
         email_attempts = CASE WHEN r.remind_at = EXCLUDED.remind_at THEN r.email_attempts ELSE 0 END,
         updated_at = now()";

const DUE_SQL: &str = "SELECT r.account_id, r.id
     FROM app.reminders r
     WHERE r.emailed_at IS NULL
       AND r.remind_at <= $1
       AND r.remind_at > $2
       AND r.email_attempts < $3
       AND (r.email_tried_at IS NULL OR r.email_tried_at <= $4)
       AND NOT EXISTS (
           SELECT 1 FROM app.notification_preferences p
           WHERE p.account_id = r.account_id AND NOT p.reminder_emails
       )
     ORDER BY r.remind_at
     LIMIT $5";

const CLAIM_SQL: &str = "UPDATE app.reminders
     SET email_tried_at = $3, email_attempts = email_attempts + 1
     WHERE account_id = $1 AND id = $2
       AND emailed_at IS NULL
       AND remind_at <= $3
       AND email_attempts < $4
       AND (email_tried_at IS NULL OR email_tried_at <= $5)
     RETURNING clerk_user_id, title, place, href";

pub struct PostgresReminderStore {
    pool: PgPool,
}

impl PostgresReminderStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn reminder_of(row: &PgRow) -> Result<Reminder, sqlx::Error> {
    Ok(Reminder {
        id: row.try_get("id")?,
        input: ReminderInput {
            deal_key: row.try_get("deal_key")?,
            title: row.try_get("title")?,
            place: row.try_get("place")?,
            href: row.try_get("href")?,
            at: row.try_get("remind_at")?,
        },
    })
}

#[async_trait]
impl ReminderStore for PostgresReminderStore {
    async fn list(&self, account_id: Uuid, limit: i64) -> anyhow::Result<Vec<Reminder>> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        let reminders = sqlx::query(LIST_SQL)
            .bind(account_id)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?
            .iter()
            .map(reminder_of)
            .collect::<Result<Vec<_>, _>>()?;
        tx.commit().await?;
        Ok(reminders)
    }

    async fn save(
        &self,
        account_id: Uuid,
        clerk_user_id: &str,
        reminder: &Reminder,
        limit: i64,
    ) -> anyhow::Result<bool> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        sqlx::query(LOCK_SQL)
            .bind(account_id.to_string())
            .execute(&mut *tx)
            .await?;
        let has_room: bool = sqlx::query_scalar(HAS_ROOM_SQL)
            .bind(account_id)
            .bind(&reminder.id)
            .bind(limit)
            .fetch_one(&mut *tx)
            .await?;
        if !has_room {
            return Ok(false);
        }
        sqlx::query(SAVE_SQL)
            .bind(account_id)
            .bind(&reminder.id)
            .bind(clerk_user_id)
            .bind(&reminder.input.deal_key)
            .bind(&reminder.input.title)
            .bind(&reminder.input.place)
            .bind(&reminder.input.href)
            .bind(reminder.input.at)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn remove(&self, account_id: Uuid, id: &str) -> anyhow::Result<()> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        sqlx::query("DELETE FROM app.reminders WHERE account_id = $1 AND id = $2")
            .bind(account_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

#[async_trait]
impl DueReminders for PostgresReminderStore {
    async fn due(&self, now: DateTime<Utc>, limit: i64) -> anyhow::Result<Vec<DueReminder>> {
        let mut tx = db::user_tx(&self.pool, Uuid::nil()).await?;
        sqlx::query("SELECT set_config('app.reminder_run', 'on', true)")
            .execute(&mut *tx)
            .await?;
        let due = sqlx::query(DUE_SQL)
            .bind(now)
            .bind(now - EMAIL_WINDOW)
            .bind(MAX_EMAIL_ATTEMPTS)
            .bind(now - EMAIL_RETRY_AFTER)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?
            .iter()
            .map(|row| {
                Ok(DueReminder {
                    account_id: row.try_get("account_id")?,
                    id: row.try_get("id")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()?;
        tx.commit().await?;
        Ok(due)
    }

    async fn claim(
        &self,
        due: &DueReminder,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Option<ReminderEmail>> {
        let mut tx = db::user_tx(&self.pool, due.account_id).await?;
        let email = sqlx::query(CLAIM_SQL)
            .bind(due.account_id)
            .bind(&due.id)
            .bind(now)
            .bind(MAX_EMAIL_ATTEMPTS)
            .bind(now - EMAIL_RETRY_AFTER)
            .fetch_optional(&mut *tx)
            .await?
            .map(|row| {
                Ok::<_, sqlx::Error>(ReminderEmail {
                    clerk_user_id: row.try_get("clerk_user_id")?,
                    title: row.try_get("title")?,
                    place: row.try_get("place")?,
                    href: row.try_get("href")?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(email)
    }

    async fn mark_emailed(&self, due: &DueReminder, now: DateTime<Utc>) -> anyhow::Result<()> {
        let mut tx = db::user_tx(&self.pool, due.account_id).await?;
        sqlx::query(
            "UPDATE app.reminders SET emailed_at = $3
             WHERE account_id = $1 AND id = $2 AND remind_at <= $3",
        )
        .bind(due.account_id)
        .bind(&due.id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
