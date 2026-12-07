use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::application::Store;
use crate::domain::{Error, Item};

pub struct PostgresWishlistStore {
    pool: PgPool,
}

impl PostgresWishlistStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn read_items(&self, actor: Uuid) -> Result<Vec<Item>, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let rows = sqlx::query(
            "
			SELECT listing_id, market, title, specs, image, price, saved_at
			FROM app.wishlist_items
			WHERE account_id = $1
			ORDER BY saved_at DESC, listing_id",
        )
        .bind(actor)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        rows.iter()
            .map(|row| {
                Ok(Item {
                    listing_id: row.try_get(0)?,
                    market: row.try_get(1)?,
                    title: row.try_get(2)?,
                    specs: row.try_get(3)?,
                    image: row.try_get(4)?,
                    price: row.try_get::<i32, _>(5)?.into(),
                    saved_at: row.try_get::<DateTime<Utc>, _>(6)?,
                })
            })
            .collect()
    }

    async fn upsert_item(&self, actor: Uuid, item: &Item, limit: i64) -> Result<(), Error> {
        let mut tx = db::user_tx(&self.pool, actor).await.map_err(failed)?;
        let (count, already_saved): (i64, bool) = sqlx::query_as(
            "
			SELECT count(*), COALESCE(bool_or(listing_id = $2), false)
			FROM app.wishlist_items
			WHERE account_id = $1",
        )
        .bind(actor)
        .bind(&item.listing_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        if !already_saved && count >= limit {
            return Err(Error::Full);
        }
        sqlx::query(
            "
			INSERT INTO app.wishlist_items (account_id, listing_id, market, title, specs, image, price, saved_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
			ON CONFLICT (account_id, listing_id) DO UPDATE
			   SET market = EXCLUDED.market, title = EXCLUDED.title, specs = EXCLUDED.specs,
			       image = EXCLUDED.image, price = EXCLUDED.price",
        )
        .bind(actor)
        .bind(&item.listing_id)
        .bind(&item.market)
        .bind(&item.title)
        .bind(&item.specs)
        .bind(&item.image)
        .bind(item.price)
        .bind(item.saved_at)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    async fn delete_item(&self, actor: Uuid, listing_id: &str) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        sqlx::query("DELETE FROM app.wishlist_items WHERE account_id = $1 AND listing_id = $2")
            .bind(actor)
            .bind(listing_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }
}

#[async_trait]
impl Store for PostgresWishlistStore {
    async fn list(&self, actor: Uuid) -> Result<Vec<Item>, Error> {
        Ok(self.read_items(actor).await.context("list wishlist")?)
    }

    async fn save(&self, actor: Uuid, item: &Item, limit: i64) -> Result<(), Error> {
        self.upsert_item(actor, item, limit)
            .await
            .map_err(|error| match error {
                Error::Store(source) => Error::Store(source.context("save to wishlist")),
                other => other,
            })
    }

    async fn remove(&self, actor: Uuid, listing_id: &str) -> Result<(), Error> {
        Ok(self
            .delete_item(actor, listing_id)
            .await
            .context("remove from wishlist")?)
    }
}

fn failed(error: sqlx::Error) -> Error {
    Error::Store(error.into())
}
