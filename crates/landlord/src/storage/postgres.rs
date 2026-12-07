use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use rt_core::db;
use rt_core::web::null_as_default;
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgRow;
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::application::Store;
use crate::domain::{
    Error, Line, MIN_REPORTS, Manager, NewManager, NewReview, PriceLine, PriceReport, Ratings,
    Review, SharedDeal, ZipSummary,
};

const UNIQUE_VIOLATION: &str = "23505";

macro_rules! manager_query {
    ($filter:literal) => {
        concat!(
            "
	SELECT m.id, m.market, m.name, m.area, m.fees,
	       count(r.author_id)::int,
	       COALESCE(avg(r.pays_on_time), 0)::float8, COALESCE(avg(r.no_surprise_fees), 0)::float8,
	       COALESCE(avg(r.answers_fast), 0)::float8, COALESCE(avg(r.good_tenants), 0)::float8,
	       COALESCE(sum(r.months), 0)::int, COALESCE(sum(r.late_months), 0)::int
	FROM app.managers m
	LEFT JOIN app.manager_reviews r ON r.manager_id = m.id",
            $filter
        )
    };
}

const LIST_MANAGERS: &str = manager_query!(
    "
			WHERE m.market = $1
			GROUP BY m.id
			ORDER BY count(r.author_id) DESC, lower(m.name)"
);
const GET_MANAGER: &str = manager_query!(" WHERE m.id = $1 GROUP BY m.id");

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredLine {
    #[serde(deserialize_with = "null_as_default")]
    label: String,
    #[serde(deserialize_with = "null_as_default")]
    value: String,
}

pub struct PostgresStore {
    pool: PgPool,
}

impl PostgresStore {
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

    async fn market_managers(
        &self,
        viewer: Option<Uuid>,
        market: &str,
    ) -> Result<Vec<Manager>, sqlx::Error> {
        let mut tx = self.viewer_tx(viewer).await?;
        let rows = sqlx::query(LIST_MANAGERS)
            .bind(market)
            .fetch_all(&mut *tx)
            .await?;
        let managers = with_reviews(&mut tx, viewer, rows).await?;
        tx.commit().await?;
        Ok(managers)
    }

    async fn find_managers(
        &self,
        viewer: Option<Uuid>,
        id: Uuid,
    ) -> Result<Vec<Manager>, sqlx::Error> {
        let mut tx = self.viewer_tx(viewer).await?;
        let rows = sqlx::query(GET_MANAGER)
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
        let managers = with_reviews(&mut tx, viewer, rows).await?;
        tx.commit().await?;
        Ok(managers)
    }

    async fn insert_manager(
        &self,
        actor: Uuid,
        id: Uuid,
        input: &NewManager,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut tx = db::user_tx(&self.pool, actor).await.map_err(failed)?;
        require_profile(&mut tx, actor).await?;
        sqlx::query(
            "
			INSERT INTO app.managers (id, added_by, market, name, area, fees, created_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(actor)
        .bind(&input.market)
        .bind(&input.name)
        .bind(&input.area)
        .bind(&input.fees)
        .bind(at)
        .execute(&mut *tx)
        .await
        .map_err(duplicate_or_failed)?;
        tx.commit().await.map_err(duplicate_or_failed)
    }

    async fn upsert_review(
        &self,
        actor: Uuid,
        manager_id: Uuid,
        input: &NewReview,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut tx = db::user_tx(&self.pool, actor).await.map_err(failed)?;
        require_profile(&mut tx, actor).await?;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM app.managers WHERE id = $1)")
                .bind(manager_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(failed)?;
        if !exists {
            return Err(Error::NotFound);
        }
        sqlx::query(
            "
			INSERT INTO app.manager_reviews (manager_id, author_id, pays_on_time, no_surprise_fees,
			    answers_fast, good_tenants, doors, months, late_months, body, created_at, updated_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11)
			ON CONFLICT (manager_id, author_id) DO UPDATE SET
			    pays_on_time = EXCLUDED.pays_on_time, no_surprise_fees = EXCLUDED.no_surprise_fees,
			    answers_fast = EXCLUDED.answers_fast, good_tenants = EXCLUDED.good_tenants,
			    doors = EXCLUDED.doors, months = EXCLUDED.months, late_months = EXCLUDED.late_months,
			    body = EXCLUDED.body, updated_at = EXCLUDED.updated_at",
        )
        .bind(manager_id)
        .bind(actor)
        .bind(input.pays_on_time)
        .bind(input.no_surprise_fees)
        .bind(input.answers_fast)
        .bind(input.good_tenants)
        .bind(input.doors)
        .bind(input.months)
        .bind(input.late_months)
        .bind(&input.body)
        .bind(at)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    async fn remove_review(&self, actor: Uuid, manager_id: Uuid) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        sqlx::query("DELETE FROM app.manager_reviews WHERE manager_id = $1 AND author_id = $2")
            .bind(manager_id)
            .bind(actor)
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }

    async fn read_price_zips(&self) -> Result<Vec<ZipSummary>, sqlx::Error> {
        let mut tx = self.viewer_tx(None).await?;
        let rows: Vec<(String, i32)> =
            sqlx::query_as("SELECT zip_code, services FROM app.price_zips($1)")
                .bind(MIN_REPORTS)
                .fetch_all(&mut *tx)
                .await?;
        tx.commit().await?;
        Ok(rows
            .into_iter()
            .map(|(zip, services)| ZipSummary {
                zip,
                services: services.into(),
            })
            .collect())
    }

    async fn read_price_summary(&self, zip: &str) -> Result<Vec<PriceLine>, sqlx::Error> {
        let mut tx = self.viewer_tx(None).await?;
        let rows: Vec<(String, i32, i32, i32, i32, NaiveDate)> = sqlx::query_as(
            "
			SELECT service, median, low, high, reports, latest FROM app.price_summary($1, $2)",
        )
        .bind(zip)
        .bind(MIN_REPORTS)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(rows
            .into_iter()
            .map(|(service, median, low, high, reports, latest)| PriceLine {
                service,
                median: median.into(),
                low: low.into(),
                high: high.into(),
                reports: reports.into(),
                latest: Some(latest),
            })
            .collect())
    }

    async fn insert_price_report(&self, report: &PriceReport) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, report.author).await?;
        sqlx::query(
            "
			INSERT INTO app.price_reports (id, author_id, zip_code, service, amount, paid_on, created_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(report.id)
        .bind(report.author)
        .bind(&report.zip)
        .bind(&report.service)
        .bind(report.amount)
        .bind(report.paid_on)
        .bind(report.created)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    async fn remove_price_report(&self, actor: Uuid, id: Uuid) -> Result<u64, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let deleted = sqlx::query("DELETE FROM app.price_reports WHERE id = $1 AND author_id = $2")
            .bind(id)
            .bind(actor)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(deleted)
    }

    async fn insert_shared_deal(&self, deal: &SharedDeal) -> Result<(), sqlx::Error> {
        let breakdown: Vec<StoredLine> = deal
            .breakdown
            .iter()
            .map(|line| StoredLine {
                label: line.label.clone(),
                value: line.value.clone(),
            })
            .collect();
        let mut tx = db::user_tx(&self.pool, deal.author_id).await?;
        sqlx::query(
            "
			INSERT INTO app.shared_deals (id, token, author_id, sender_name, phone, image, image_alt,
			                             statement, breakdown, caption, created_at, expires_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(deal.id)
        .bind(&deal.token)
        .bind(deal.author_id)
        .bind(&deal.sender_name)
        .bind(&deal.phone)
        .bind(&deal.image)
        .bind(&deal.image_alt)
        .bind(&deal.statement)
        .bind(Json(breakdown))
        .bind(&deal.caption)
        .bind(deal.created_at)
        .bind(deal.expires_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    async fn find_shared_deal(&self, token: &str) -> Result<Option<SharedDeal>, sqlx::Error> {
        let mut tx = self.viewer_tx(None).await?;
        let row = sqlx::query(
            "
			SELECT id, token, author_id, sender_name, phone, image, image_alt, statement, breakdown,
			       caption, created_at, expires_at
			FROM app.shared_deals WHERE token = $1",
        )
        .bind(token)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let deal = shared_deal_from_row(&row)?;
        tx.commit().await?;
        Ok(Some(deal))
    }

    async fn remove_shared_deal(&self, actor: Uuid, token: &str) -> Result<u64, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let deleted =
            sqlx::query("DELETE FROM app.shared_deals WHERE token = $1 AND author_id = $2")
                .bind(token)
                .bind(actor)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        tx.commit().await?;
        Ok(deleted)
    }
}

#[async_trait]
impl Store for PostgresStore {
    async fn list_managers(
        &self,
        viewer: Option<Uuid>,
        market: &str,
    ) -> Result<Vec<Manager>, Error> {
        self.market_managers(viewer, market)
            .await
            .map_err(|error| during("list managers", failed(error)))
    }

    async fn get_manager(&self, viewer: Option<Uuid>, id: Uuid) -> Result<Manager, Error> {
        self.find_managers(viewer, id)
            .await
            .map_err(|error| during("get manager", failed(error)))?
            .into_iter()
            .next()
            .ok_or(Error::NotFound)
    }

    async fn create_manager(
        &self,
        actor: Uuid,
        id: Uuid,
        input: &NewManager,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        self.insert_manager(actor, id, input, at)
            .await
            .map_err(|error| during("create manager", error))
    }

    async fn save_review(
        &self,
        actor: Uuid,
        manager_id: Uuid,
        input: &NewReview,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        self.upsert_review(actor, manager_id, input, at)
            .await
            .map_err(|error| during("save review", error))
    }

    async fn delete_review(&self, actor: Uuid, manager_id: Uuid) -> Result<(), Error> {
        self.remove_review(actor, manager_id)
            .await
            .map_err(|error| during("delete review", failed(error)))
    }

    async fn price_zips(&self) -> Result<Vec<ZipSummary>, Error> {
        self.read_price_zips()
            .await
            .map_err(|error| during("price zips", failed(error)))
    }

    async fn price_summary(&self, zip: &str) -> Result<Vec<PriceLine>, Error> {
        self.read_price_summary(zip)
            .await
            .map_err(|error| during("price summary", failed(error)))
    }

    async fn create_price_report(&self, report: &PriceReport) -> Result<(), Error> {
        self.insert_price_report(report)
            .await
            .map_err(|error| during("create price report", failed(error)))
    }

    async fn delete_price_report(&self, actor: Uuid, id: Uuid) -> Result<(), Error> {
        let deleted = self
            .remove_price_report(actor, id)
            .await
            .map_err(|error| during("delete price report", failed(error)))?;
        if deleted == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    async fn create_shared_deal(&self, deal: &SharedDeal) -> Result<(), Error> {
        self.insert_shared_deal(deal)
            .await
            .map_err(|error| during("create shared deal", failed(error)))
    }

    async fn get_shared_deal(&self, token: &str) -> Result<SharedDeal, Error> {
        self.find_shared_deal(token)
            .await
            .map_err(|error| during("get shared deal", failed(error)))?
            .ok_or(Error::NotFound)
    }

    async fn delete_shared_deal(&self, actor: Uuid, token: &str) -> Result<(), Error> {
        let deleted = self
            .remove_shared_deal(actor, token)
            .await
            .map_err(|error| during("delete shared deal", failed(error)))?;
        if deleted == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
}

fn failed(error: sqlx::Error) -> Error {
    Error::Store(error.into())
}

fn duplicate_or_failed(error: sqlx::Error) -> Error {
    if db::error_code(&error).as_deref() == Some(UNIQUE_VIOLATION) {
        return Error::Duplicate;
    }
    failed(error)
}

fn during(action: &'static str, error: Error) -> Error {
    match error {
        Error::Store(source) => Error::Store(source.context(action)),
        other => other,
    }
}

async fn require_profile(connection: &mut PgConnection, account: Uuid) -> Result<(), Error> {
    let has: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM app.profiles WHERE id = $1)")
        .bind(account)
        .fetch_one(connection)
        .await
        .map_err(failed)?;
    if !has {
        return Err(Error::ProfileMissing);
    }
    Ok(())
}

fn shared_deal_from_row(row: &PgRow) -> Result<SharedDeal, sqlx::Error> {
    let Json(breakdown): Json<Vec<Option<StoredLine>>> = row.try_get(8)?;
    Ok(SharedDeal {
        id: row.try_get(0)?,
        token: row.try_get(1)?,
        author_id: row.try_get(2)?,
        sender_name: row.try_get(3)?,
        phone: row.try_get(4)?,
        image: row.try_get(5)?,
        image_alt: row.try_get(6)?,
        statement: row.try_get(7)?,
        breakdown: breakdown
            .into_iter()
            .map(|line| {
                let line = line.unwrap_or_default();
                Line {
                    label: line.label,
                    value: line.value,
                }
            })
            .collect(),
        caption: row.try_get(9)?,
        created_at: row.try_get(10)?,
        expires_at: row.try_get(11)?,
    })
}

fn manager_from_row(row: &PgRow) -> Result<Manager, sqlx::Error> {
    Ok(Manager {
        id: row.try_get(0)?,
        market: row.try_get(1)?,
        name: row.try_get(2)?,
        area: row.try_get(3)?,
        fees: row.try_get(4)?,
        reviews: row.try_get::<i32, _>(5)?.into(),
        ratings: Ratings {
            pays_on_time: row.try_get(6)?,
            no_surprise_fees: row.try_get(7)?,
            answers_fast: row.try_get(8)?,
            good_tenants: row.try_get(9)?,
        },
        months: row.try_get::<i32, _>(10)?.into(),
        late_months: row.try_get::<i32, _>(11)?.into(),
        featured: None,
        mine: None,
    })
}

fn review_from_row(row: &PgRow) -> Result<Review, sqlx::Error> {
    let small = |index: usize| row.try_get::<i16, _>(index);
    Ok(Review {
        author_id: row.try_get(2)?,
        handle: row.try_get(3)?,
        avatar_url: row.try_get(4)?,
        ratings: Ratings {
            pays_on_time: small(5)?.into(),
            no_surprise_fees: small(6)?.into(),
            answers_fast: small(7)?.into(),
            good_tenants: small(8)?.into(),
        },
        doors: small(9)?.into(),
        months: small(10)?.into(),
        late_months: small(11)?.into(),
        body: row.try_get(12)?,
        updated_at: row.try_get(13)?,
    })
}

async fn with_reviews(
    connection: &mut PgConnection,
    viewer: Option<Uuid>,
    rows: Vec<PgRow>,
) -> Result<Vec<Manager>, sqlx::Error> {
    let mut managers = rows
        .iter()
        .map(manager_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    if managers.is_empty() {
        return Ok(managers);
    }
    let ids: Vec<Uuid> = managers.iter().map(|manager| manager.id).collect();
    let index: HashMap<Uuid, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let reviews = sqlx::query(
        "
		(SELECT DISTINCT ON (r.manager_id) false, r.manager_id, r.author_id, p.handle, p.avatar_url,
		        r.pays_on_time, r.no_surprise_fees, r.answers_fast, r.good_tenants,
		        r.doors, r.months, r.late_months, r.body, r.updated_at
		   FROM app.manager_reviews r JOIN app.profiles p ON p.id = r.author_id
		  WHERE r.manager_id = ANY($1) AND r.body <> ''
		  ORDER BY r.manager_id, r.updated_at DESC)
		UNION ALL
		(SELECT true, r.manager_id, r.author_id, p.handle, p.avatar_url,
		        r.pays_on_time, r.no_surprise_fees, r.answers_fast, r.good_tenants,
		        r.doors, r.months, r.late_months, r.body, r.updated_at
		   FROM app.manager_reviews r JOIN app.profiles p ON p.id = r.author_id
		  WHERE r.manager_id = ANY($1) AND r.author_id = $2::uuid)",
    )
    .bind(&ids)
    .bind(viewer)
    .fetch_all(connection)
    .await?;
    for row in &reviews {
        let mine: bool = row.try_get(0)?;
        let manager_id: Uuid = row.try_get(1)?;
        let review = review_from_row(row)?;
        if let Some(&position) = index.get(&manager_id) {
            let manager = &mut managers[position];
            if mine {
                manager.mine = Some(review);
            } else {
                manager.featured = Some(review);
            }
        }
    }
    Ok(managers)
}
