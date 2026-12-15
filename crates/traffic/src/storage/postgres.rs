use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::application::Store;
use crate::domain::{Error, PageStats};

pub struct PostgresTrafficStore {
    pool: PgPool,
}

impl PostgresTrafficStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl Store for PostgresTrafficStore {
    async fn record(&self, path: &str, visitor: &str, at: DateTime<Utc>) -> Result<(), Error> {
        sqlx::query(
            "
			INSERT INTO app.page_visits (id, path, visitor, visited_at)
			VALUES ($1, $2, $3, $4)
			",
        )
        .bind(Uuid::new_v4())
        .bind(path)
        .bind(visitor)
        .bind(at)
        .execute(&self.pool)
        .await
        .context("record page visit")?;
        Ok(())
    }

    async fn summary(&self, since: DateTime<Utc>) -> Result<Vec<PageStats>, Error> {
        let rows = sqlx::query(
            "
			SELECT path, count(*) AS views, count(DISTINCT visitor) AS visitors
			FROM app.page_visits
			WHERE visited_at >= $1
			GROUP BY path
			ORDER BY path
			",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await
        .context("summarise page visits")?;
        rows.iter()
            .map(|row| {
                Ok(PageStats {
                    path: row.try_get("path")?,
                    views: row.try_get("views")?,
                    visitors: row.try_get("visitors")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
            .context("read page visit summary")
            .map_err(Error::from)
    }
}
