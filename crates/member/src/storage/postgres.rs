use anyhow::Context;
use async_trait::async_trait;
use rt_core::db;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::application::Store;
use crate::domain::{Answers, Error};

pub struct PostgresMemberStore {
    pool: PgPool,
}

impl PostgresMemberStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn read_answers(&self, actor: Uuid) -> Result<Answers, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let row = sqlx::query(
            "
			SELECT role, strategies, market_ids
			FROM app.member_answers
			WHERE account_id = $1",
        )
        .bind(actor)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        match row {
            Some(row) => Ok(Answers {
                role: row.try_get(0)?,
                strategies: row.try_get(1)?,
                market_ids: row.try_get(2)?,
            }),
            None => Ok(Answers::default()),
        }
    }

    async fn upsert_answers(&self, actor: Uuid, answers: &Answers) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        sqlx::query(
            "
			INSERT INTO app.member_answers (account_id, role, strategies, market_ids)
			VALUES ($1, $2, $3, $4)
			ON CONFLICT (account_id) DO UPDATE
			   SET role = EXCLUDED.role, strategies = EXCLUDED.strategies,
			       market_ids = EXCLUDED.market_ids, updated_at = now()",
        )
        .bind(actor)
        .bind(&answers.role)
        .bind(&answers.strategies)
        .bind(&answers.market_ids)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }
}

#[async_trait]
impl Store for PostgresMemberStore {
    async fn read(&self, actor: Uuid) -> Result<Answers, Error> {
        Ok(self
            .read_answers(actor)
            .await
            .context("read member answers")?)
    }

    async fn write(&self, actor: Uuid, answers: &Answers) -> Result<(), Error> {
        Ok(self
            .upsert_answers(actor, answers)
            .await
            .context("save member answers")?)
    }
}
