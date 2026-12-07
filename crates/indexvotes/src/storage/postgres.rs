use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::application::Store;
use crate::domain::{Answer, Error, Scope, Tallies, Tally};

pub struct PostgresIndexVoteStore {
    pool: PgPool,
}

impl PostgresIndexVoteStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn viewer_tx(
        &self,
        viewer: Option<Uuid>,
    ) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        match viewer {
            Some(viewer) => db::user_tx(&self.pool, viewer).await,
            None => self.pool.begin_with("BEGIN READ ONLY").await,
        }
    }

    async fn read_tallies(&self, viewer: Option<Uuid>) -> Result<Tallies, sqlx::Error> {
        let mut tx = self.viewer_tx(viewer).await?;
        let rows: Vec<(String, i64, i64, String)> = sqlx::query_as(
            "
			SELECT scope,
			       count(*) FILTER (WHERE answer = 'buy'),
			       count(*) FILTER (WHERE answer = 'rent'),
			       COALESCE(max(answer) FILTER (WHERE account_id = $1::uuid), '')
			FROM app.index_votes
			GROUP BY scope",
        )
        .bind(viewer)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(rows
            .into_iter()
            .filter_map(|(scope, buy, rent, mine)| {
                let tally = Tally {
                    buy,
                    rent,
                    mine: Answer::from_stored(&mine),
                };
                Some((Scope::from_stored(&scope)?, tally))
            })
            .collect())
    }

    async fn upsert_vote(
        &self,
        actor: Uuid,
        scope: Scope,
        answer: Answer,
        at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        sqlx::query(
            "
			INSERT INTO app.index_votes (account_id, scope, answer, created_at, updated_at)
			VALUES ($1, $2, $3, $4, $4)
			ON CONFLICT (account_id, scope) DO UPDATE
			   SET answer = EXCLUDED.answer, updated_at = EXCLUDED.updated_at",
        )
        .bind(actor)
        .bind(scope.as_str())
        .bind(answer.as_str())
        .bind(at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    async fn delete_vote(&self, actor: Uuid, scope: Scope) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        sqlx::query("DELETE FROM app.index_votes WHERE account_id = $1 AND scope = $2")
            .bind(actor)
            .bind(scope.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }
}

#[async_trait]
impl Store for PostgresIndexVoteStore {
    async fn tallies(&self, viewer: Option<Uuid>) -> Result<Tallies, Error> {
        Ok(self
            .read_tallies(viewer)
            .await
            .context("tally index votes")?)
    }

    async fn vote(
        &self,
        actor: Uuid,
        scope: Scope,
        answer: Answer,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        Ok(self
            .upsert_vote(actor, scope, answer, at)
            .await
            .context("vote on index")?)
    }

    async fn unvote(&self, actor: Uuid, scope: Scope) -> Result<(), Error> {
        Ok(self
            .delete_vote(actor, scope)
            .await
            .context("unvote on index")?)
    }
}
