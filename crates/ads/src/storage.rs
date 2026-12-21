pub(crate) mod house;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgPool, Row};
use uuid::Uuid;

use crate::application::Store;
use crate::domain::{
    Ad, AdError, AdStatus, EventKind, MAX_ACCOUNT_ADS, PRICE_CENTS_PER_VIEW, Topic,
};

macro_rules! ad_columns {
    () => {
        "a.id, a.account_id, a.headline, a.body, a.cta, a.url, a.topic, a.status, a.created_at"
    };
}

fn spent_cents_sql(account: &str, price_param: u8) -> String {
    format!(
        "
    (SELECT count(*)
     FROM app.ad_events e
     JOIN app.ads o ON o.id = e.ad_id
     WHERE o.account_id = {account} AND e.kind = 'impression') * ${price_param}"
    )
}

fn topped_up_cents_sql(account: &str) -> String {
    format!(
        "
    COALESCE((SELECT sum(t.amount_cents) FROM app.ad_topups t WHERE t.account_id = {account}), 0)"
    )
}

fn balance_sql(account: &'static str, price_param: u8) -> String {
    format!(
        "({} - {})",
        topped_up_cents_sql(account),
        spent_cents_sql(account, price_param)
    )
}

pub struct PostgresAdStore {
    pool: PgPool,
}

impl PostgresAdStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn failed(action: &'static str) -> impl Fn(sqlx::Error) -> AdError {
    move |error| AdError::Other(anyhow::anyhow!("{action}: {error}"))
}

fn read_ad(row: &PgRow) -> Result<Ad, sqlx::Error> {
    let topic: String = row.try_get(6)?;
    let status: String = row.try_get(7)?;
    let created_at: DateTime<Utc> = row.try_get(8)?;
    Ok(Ad {
        id: row.try_get(0)?,
        account_id: row.try_get(1)?,
        headline: row.try_get(2)?,
        body: row.try_get(3)?,
        cta: row.try_get(4)?,
        url: row.try_get(5)?,
        topic: Topic::parse(&topic).map_err(|error| sqlx::Error::Decode(Box::new(error)))?,
        status: AdStatus::parse(&status)
            .ok_or_else(|| sqlx::Error::Decode(format!("unknown ad status {status}").into()))?,
        created_at,
        views: row.try_get(9)?,
        clicks: row.try_get(10)?,
    })
}

fn read_ads(rows: Vec<PgRow>) -> Result<Vec<Ad>, sqlx::Error> {
    rows.iter().map(read_ad).collect()
}

impl PostgresAdStore {
    async fn insert_ad(&self, ad: &Ad) -> Result<u64, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, ad.account_id).await?;
        let inserted = sqlx::query(
            "
            INSERT INTO app.ads (id, account_id, headline, body, cta, url, topic, status, created_at)
            SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9
            WHERE (SELECT count(*) FROM app.ads WHERE account_id = $2) < $10",
        )
        .bind(ad.id)
        .bind(ad.account_id)
        .bind(&ad.headline)
        .bind(&ad.body)
        .bind(&ad.cta)
        .bind(&ad.url)
        .bind(ad.topic.as_str())
        .bind(ad.status.as_str())
        .bind(ad.created_at)
        .bind(MAX_ACCOUNT_ADS)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if inserted > 0 {
            tx.commit().await?;
        }
        Ok(inserted)
    }

    async fn query_account_ads(
        &self,
        account_id: Uuid,
        limit: i64,
    ) -> Result<Vec<Ad>, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        let rows = sqlx::query(concat!(
            "
            SELECT ",
            ad_columns!(),
            ", c.views, c.clicks
            FROM app.ads a
            CROSS JOIN LATERAL (
                SELECT count(*) FILTER (WHERE e.kind = 'impression') AS views,
                       count(*) FILTER (WHERE e.kind = 'click') AS clicks
                FROM app.ad_events e WHERE e.ad_id = a.id
            ) c
            WHERE a.account_id = $1
            ORDER BY a.created_at DESC, a.id DESC
            LIMIT $2"
        ))
        .bind(account_id)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
        let ads = read_ads(rows)?;
        tx.commit().await?;
        Ok(ads)
    }

    async fn query_balance(&self, account_id: Uuid) -> Result<i64, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        let sql = format!("SELECT {}", balance_sql("$1::uuid", 2));
        let balance = sqlx::query_scalar(AssertSqlSafe(sql))
            .bind(account_id)
            .bind(PRICE_CENTS_PER_VIEW)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(balance)
    }

    async fn update_own_status(
        &self,
        account_id: Uuid,
        ad_id: Uuid,
        from: &[AdStatus],
        to: AdStatus,
    ) -> Result<bool, sqlx::Error> {
        let from: Vec<&str> = from.iter().map(|status| status.as_str()).collect();
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        let affected = sqlx::query(
            "
            UPDATE app.ads SET status = $3
            WHERE id = $2 AND account_id = $1 AND status = ANY($4)",
        )
        .bind(account_id)
        .bind(ad_id)
        .bind(to.as_str())
        .bind(from)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(affected > 0)
    }

    async fn query_pending(&self, actor: Uuid, limit: i64) -> Result<Vec<Ad>, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let rows = sqlx::query(concat!(
            "
            SELECT ",
            ad_columns!(),
            ", 0::bigint, 0::bigint
            FROM app.ads a
            WHERE a.status = 'pending'
            ORDER BY a.created_at, a.id
            LIMIT $1"
        ))
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
        let ads = read_ads(rows)?;
        tx.commit().await?;
        Ok(ads)
    }

    async fn update_pending(
        &self,
        actor: Uuid,
        ad_id: Uuid,
        to: AdStatus,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let affected =
            sqlx::query("UPDATE app.ads SET status = $2 WHERE id = $1 AND status = 'pending'")
                .bind(ad_id)
                .bind(to.as_str())
                .execute(&mut *tx)
                .await?
                .rows_affected();
        tx.commit().await?;
        Ok(affected > 0)
    }

    async fn query_servable(
        &self,
        topic: Topic,
        price_cents_per_view: i64,
    ) -> Result<Option<Ad>, sqlx::Error> {
        let sql = format!(
            "
            SELECT {}, 0::bigint, 0::bigint
            FROM app.ads a
            WHERE a.status = 'active' AND a.topic = $1
              AND {} > 0
            ORDER BY random()
            LIMIT 1",
            ad_columns!(),
            balance_sql("a.account_id", 2)
        );
        let mut tx = self.pool.begin_with("BEGIN READ ONLY").await?;
        let rows = sqlx::query(AssertSqlSafe(sql))
            .bind(topic.as_str())
            .bind(price_cents_per_view)
            .fetch_all(&mut *tx)
            .await?;
        let ads = read_ads(rows)?;
        tx.commit().await?;
        Ok(ads.into_iter().next())
    }

    async fn query_active_url(&self, ad_id: Uuid) -> Result<Option<String>, sqlx::Error> {
        let mut tx = self.pool.begin_with("BEGIN READ ONLY").await?;
        let target =
            sqlx::query_scalar("SELECT url FROM app.ads WHERE id = $1 AND status = 'active'")
                .bind(ad_id)
                .fetch_optional(&mut *tx)
                .await?;
        tx.commit().await?;
        Ok(target)
    }

    async fn insert_top_up(
        &self,
        top_up_id: Uuid,
        account_id: Uuid,
        stripe_session_id: &str,
        amount_cents: i64,
    ) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, account_id).await?;
        sqlx::query(
            "
            INSERT INTO app.ad_topups (id, account_id, stripe_session_id, amount_cents)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (stripe_session_id) DO NOTHING",
        )
        .bind(top_up_id)
        .bind(account_id)
        .bind(stripe_session_id)
        .bind(amount_cents)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }
}

#[async_trait]
impl Store for PostgresAdStore {
    async fn create_ad(&self, ad: &Ad) -> Result<(), AdError> {
        let inserted = self.insert_ad(ad).await.map_err(failed("insert ad"))?;
        if inserted == 0 {
            return Err(AdError::TooManyAds);
        }
        Ok(())
    }

    async fn ads_for_account(&self, account_id: Uuid, limit: i64) -> Result<Vec<Ad>, AdError> {
        self.query_account_ads(account_id, limit)
            .await
            .map_err(failed("query account ads"))
    }

    async fn balance_cents(&self, account_id: Uuid) -> Result<i64, AdError> {
        self.query_balance(account_id)
            .await
            .map_err(failed("query ad balance"))
    }

    async fn change_own_status(
        &self,
        account_id: Uuid,
        ad_id: Uuid,
        from: &[AdStatus],
        to: AdStatus,
    ) -> Result<bool, AdError> {
        self.update_own_status(account_id, ad_id, from, to)
            .await
            .map_err(failed("update ad status"))
    }

    async fn pending_ads(&self, actor: Uuid, limit: i64) -> Result<Vec<Ad>, AdError> {
        self.query_pending(actor, limit)
            .await
            .map_err(failed("query pending ads"))
    }

    async fn review(&self, actor: Uuid, ad_id: Uuid, to: AdStatus) -> Result<bool, AdError> {
        self.update_pending(actor, ad_id, to)
            .await
            .map_err(failed("review ad"))
    }

    async fn serve_ad(
        &self,
        topic: Topic,
        price_cents_per_view: i64,
    ) -> Result<Option<Ad>, AdError> {
        self.query_servable(topic, price_cents_per_view)
            .await
            .map_err(failed("query ad to serve"))
    }

    async fn record_event(
        &self,
        event_id: Uuid,
        ad_id: Uuid,
        kind: EventKind,
    ) -> Result<(), AdError> {
        sqlx::query("INSERT INTO app.ad_events (id, ad_id, kind) VALUES ($1, $2, $3)")
            .bind(event_id)
            .bind(ad_id)
            .bind(kind.as_str())
            .execute(&self.pool)
            .await
            .map_err(failed("insert ad event"))?;
        Ok(())
    }

    async fn active_ad_url(&self, ad_id: Uuid) -> Result<String, AdError> {
        self.query_active_url(ad_id)
            .await
            .map_err(failed("query ad url"))?
            .ok_or(AdError::NotFound)
    }

    async fn credit_top_up(
        &self,
        top_up_id: Uuid,
        account_id: Uuid,
        stripe_session_id: &str,
        amount_cents: i64,
    ) -> Result<(), AdError> {
        self.insert_top_up(top_up_id, account_id, stripe_session_id, amount_cents)
            .await
            .map_err(failed("insert ad top-up"))
    }
}
