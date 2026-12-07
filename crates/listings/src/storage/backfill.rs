use sqlx::PgPool;
use uuid::Uuid;

use crate::domain::HotlinkedPhoto;

pub struct PostgresPhotoBackfillStore {
    pool: PgPool,
}

impl PostgresPhotoBackfillStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn hotlinked(&self, stored_route: &str) -> anyhow::Result<Vec<HotlinkedPhoto>> {
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT id, image_url FROM app.listings
             WHERE image_url <> '' AND image_url NOT LIKE '%' || $1 || '/%'
             ORDER BY created_at",
        )
        .bind(stored_route)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, image_url)| HotlinkedPhoto { id, image_url })
            .collect())
    }

    pub async fn save_image_url(&self, id: Uuid, image_url: &str) -> anyhow::Result<()> {
        let result = sqlx::query("UPDATE app.listings SET image_url = $1 WHERE id = $2")
            .bind(image_url)
            .bind(id)
            .execute(&self.pool)
            .await?;
        anyhow::ensure!(result.rows_affected() == 1, "no rows in result set");
        Ok(())
    }
}
