use async_trait::async_trait;
use chrono::NaiveDate;
use rt_core::db;
use sqlx::PgPool;
use uuid::Uuid;

use crate::application::Store;
use crate::domain::Kind;

pub struct PostgresStore {
    pool: PgPool,
}

impl PostgresStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl Store for PostgresStore {
    async fn record(
        &self,
        account_id: Uuid,
        kind: Kind,
        item: &str,
        period: NaiveDate,
        limit: i64,
        id: Uuid,
    ) -> anyhow::Result<(bool, i64)> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("meter:{account_id}:{}", kind.as_str()))
            .execute(&mut *tx)
            .await
            .map_err(|error| anyhow::anyhow!("lock meter: {error}"))?;
        let (used, already): (i64, bool) = sqlx::query_as(
            "SELECT count(*), coalesce(bool_or(item = $4), false)
             FROM app.meter_uses
             WHERE account_id = $1 AND kind = $2 AND period = $3",
        )
        .bind(account_id)
        .bind(kind.as_str())
        .bind(period)
        .bind(item)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| anyhow::anyhow!("count meter uses: {error}"))?;
        let (allowed, used) = if already {
            (true, used)
        } else if used >= limit {
            (false, used)
        } else {
            sqlx::query(
                "INSERT INTO app.meter_uses (id, account_id, kind, item, period) VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(id)
            .bind(account_id)
            .bind(kind.as_str())
            .bind(item)
            .bind(period)
            .execute(&mut *tx)
            .await
            .map_err(|error| anyhow::anyhow!("record meter use: {error}"))?;
            (true, used + 1)
        };
        tx.commit().await?;
        Ok((allowed, used))
    }
}
