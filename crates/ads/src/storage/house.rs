use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use rt_core::db;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use super::failed;
use crate::application::house::HouseStore;
use crate::domain::house::{
    DayStats, HouseAd, HouseAdContent, HouseStatus, MAX_HOUSE_ADS, Placement,
};
use crate::domain::{AdError, EventKind};

pub struct PostgresHouseAdStore {
    pool: PgPool,
}

impl PostgresHouseAdStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn query_ads(&self, actor: Uuid, since: NaiveDate) -> Result<Vec<HouseAd>, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let rows = sqlx::query(
            "
            SELECT a.id, a.sponsor, a.headline, a.body, a.cta, a.url, a.image, a.placements,
                   a.status, a.created_at, c.views, c.clicks
            FROM app.house_ads a
            CROSS JOIN LATERAL (
                SELECT count(*) FILTER (WHERE e.kind = 'impression') AS views,
                       count(*) FILTER (WHERE e.kind = 'click') AS clicks
                FROM app.house_ad_events e
                WHERE e.ad_id = a.id AND e.created_at >= $1::date::timestamp AT TIME ZONE 'UTC'
            ) c
            ORDER BY a.status, a.created_at DESC, a.id
            LIMIT $2",
        )
        .bind(since)
        .bind(MAX_HOUSE_ADS)
        .fetch_all(&mut *tx)
        .await?;
        let ads = rows.iter().map(read_ad).collect::<Result<_, _>>()?;
        tx.commit().await?;
        Ok(ads)
    }

    async fn query_days(
        &self,
        actor: Uuid,
        since: NaiveDate,
    ) -> Result<Vec<DayStats>, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let rows = sqlx::query(
            "
            SELECT (e.created_at AT TIME ZONE 'UTC')::date AS day,
                   count(*) FILTER (WHERE e.kind = 'impression') AS views,
                   count(*) FILTER (WHERE e.kind = 'click') AS clicks
            FROM app.house_ad_events e
            WHERE e.created_at >= $1::date::timestamp AT TIME ZONE 'UTC'
            GROUP BY day
            ORDER BY day",
        )
        .bind(since)
        .fetch_all(&mut *tx)
        .await?;
        let days = rows
            .iter()
            .map(|row| {
                Ok(DayStats {
                    day: row.try_get("day")?,
                    views: row.try_get("views")?,
                    clicks: row.try_get("clicks")?,
                })
            })
            .collect::<Result<_, sqlx::Error>>()?;
        tx.commit().await?;
        Ok(days)
    }

    async fn insert(&self, actor: Uuid, ad: &HouseAd) -> Result<bool, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let inserted = sqlx::query(
            "
            INSERT INTO app.house_ads
                (id, sponsor, headline, body, cta, url, image, placements, status,
                 updated_by, created_at, updated_at)
            SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11
            WHERE (SELECT count(*) FROM app.house_ads) < $12",
        )
        .bind(ad.id)
        .bind(&ad.content.sponsor)
        .bind(&ad.content.headline)
        .bind(&ad.content.body)
        .bind(&ad.content.cta)
        .bind(&ad.content.url)
        .bind(&ad.content.image)
        .bind(placement_names(&ad.content))
        .bind(ad.status.as_str())
        .bind(actor)
        .bind(ad.created_at)
        .bind(MAX_HOUSE_ADS)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(inserted > 0)
    }

    async fn update_content(
        &self,
        actor: Uuid,
        ad_id: Uuid,
        content: &HouseAdContent,
        at: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let updated = sqlx::query(
            "
            UPDATE app.house_ads
            SET sponsor = $2, headline = $3, body = $4, cta = $5, url = $6, image = $7,
                placements = $8, updated_by = $9, updated_at = $10
            WHERE id = $1",
        )
        .bind(ad_id)
        .bind(&content.sponsor)
        .bind(&content.headline)
        .bind(&content.body)
        .bind(&content.cta)
        .bind(&content.url)
        .bind(&content.image)
        .bind(placement_names(content))
        .bind(actor)
        .bind(at)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(updated > 0)
    }

    async fn update_status(
        &self,
        actor: Uuid,
        ad_id: Uuid,
        status: HouseStatus,
        at: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let updated = sqlx::query(
            "
            UPDATE app.house_ads SET status = $2, updated_by = $3, updated_at = $4
            WHERE id = $1",
        )
        .bind(ad_id)
        .bind(status.as_str())
        .bind(actor)
        .bind(at)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(updated > 0)
    }
}

fn placement_names(content: &HouseAdContent) -> Vec<&'static str> {
    content
        .placements
        .iter()
        .map(|placement| placement.as_str())
        .collect()
}

fn undecodable(error: AdError) -> sqlx::Error {
    sqlx::Error::Decode(Box::new(error))
}

fn read_ad(row: &PgRow) -> Result<HouseAd, sqlx::Error> {
    let placements: Vec<String> = row.try_get("placements")?;
    let status: String = row.try_get("status")?;
    Ok(HouseAd {
        id: row.try_get("id")?,
        content: HouseAdContent {
            sponsor: row.try_get("sponsor")?,
            headline: row.try_get("headline")?,
            body: row.try_get("body")?,
            cta: row.try_get("cta")?,
            url: row.try_get("url")?,
            image: row.try_get("image")?,
            placements: placements
                .iter()
                .map(|value| Placement::parse(value).map_err(undecodable))
                .collect::<Result<_, _>>()?,
        },
        status: HouseStatus::parse(&status).map_err(undecodable)?,
        created_at: row.try_get("created_at")?,
        views: row.try_get("views")?,
        clicks: row.try_get("clicks")?,
    })
}

#[async_trait]
impl HouseStore for PostgresHouseAdStore {
    async fn ads(&self, actor: Uuid, since: NaiveDate) -> Result<Vec<HouseAd>, AdError> {
        self.query_ads(actor, since)
            .await
            .map_err(failed("query house ads"))
    }

    async fn days(&self, actor: Uuid, since: NaiveDate) -> Result<Vec<DayStats>, AdError> {
        self.query_days(actor, since)
            .await
            .map_err(failed("query house ad days"))
    }

    async fn create(&self, actor: Uuid, ad: &HouseAd) -> Result<bool, AdError> {
        self.insert(actor, ad)
            .await
            .map_err(failed("insert house ad"))
    }

    async fn edit(
        &self,
        actor: Uuid,
        ad_id: Uuid,
        content: &HouseAdContent,
        at: DateTime<Utc>,
    ) -> Result<bool, AdError> {
        self.update_content(actor, ad_id, content, at)
            .await
            .map_err(failed("edit house ad"))
    }

    async fn set_status(
        &self,
        actor: Uuid,
        ad_id: Uuid,
        status: HouseStatus,
        at: DateTime<Utc>,
    ) -> Result<bool, AdError> {
        self.update_status(actor, ad_id, status, at)
            .await
            .map_err(failed("change house ad status"))
    }

    async fn live_ad(&self, placement: Placement) -> Result<Option<HouseAd>, AdError> {
        let row = sqlx::query(
            "
            SELECT id, sponsor, headline, body, cta, url, image, placements, status, created_at,
                   0::bigint AS views, 0::bigint AS clicks
            FROM app.house_ads
            WHERE status = 'active' AND $1 = ANY (placements)
            ORDER BY random()
            LIMIT 1",
        )
        .bind(placement.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(failed("query live house ad"))?;
        row.as_ref()
            .map(read_ad)
            .transpose()
            .map_err(failed("read live house ad"))
    }

    async fn record(
        &self,
        event_id: Uuid,
        ad_id: Uuid,
        placement: Placement,
        kind: EventKind,
        at: DateTime<Utc>,
    ) -> Result<bool, AdError> {
        let inserted = sqlx::query(
            "
            INSERT INTO app.house_ad_events (id, ad_id, placement, kind, created_at)
            SELECT $1, a.id, $3, $4, $5
            FROM app.house_ads a
            WHERE a.id = $2 AND a.status = 'active' AND $3 = ANY (a.placements)",
        )
        .bind(event_id)
        .bind(ad_id)
        .bind(placement.as_str())
        .bind(kind.as_str())
        .bind(at)
        .execute(&self.pool)
        .await
        .map_err(failed("insert house ad event"))?
        .rows_affected();
        Ok(inserted > 0)
    }

    async fn url(&self, ad_id: Uuid) -> Result<Option<String>, AdError> {
        sqlx::query_scalar("SELECT url FROM app.house_ads WHERE id = $1")
            .bind(ad_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(failed("query house ad url"))
    }
}
