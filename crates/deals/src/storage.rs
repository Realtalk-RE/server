use std::collections::{BTreeMap, HashMap};

use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::types::Json;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::application::{DealStore, Outcome};
use crate::domain::{Deal, DealInput, Link, MAX_DEALS, Sub};

const LOCK_SQL: &str = "SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))";

const LIST_SQL: &str = "SELECT id, key, kind, stage, title, sub, value, numbers, snapshot, checks,
	notes, created_at, updated_at
	FROM app.deals
	WHERE owner_id = $1
	ORDER BY updated_at DESC, id
	LIMIT $2";

const FIND_SQL: &str = "SELECT id, key, kind, stage, title, sub, value, numbers, snapshot, checks,
	notes, created_at, updated_at
	FROM app.deals
	WHERE owner_id = $1 AND key = $2
	FOR UPDATE";

const SUBS_SQL: &str = "SELECT deal_id, ref, stage, title, done
	FROM app.deal_subs
	WHERE deal_id = ANY($1)
	ORDER BY deal_id, position";

const LINKS_SQL: &str = "SELECT deal_id, ref, label, href
	FROM app.deal_links
	WHERE deal_id = ANY($1)
	ORDER BY deal_id, position";

const COUNT_SQL: &str = "SELECT count(*) FROM app.deals WHERE owner_id = $1";

const INSERT_SQL: &str = "INSERT INTO app.deals (owner_id, key, kind, stage, title, sub, value,
	numbers, snapshot, checks, notes, created_at, updated_at)
	VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
	RETURNING id";

const UPDATE_SQL: &str = "UPDATE app.deals
	SET kind = $2, stage = $3, title = $4, sub = $5, value = $6, numbers = $7, snapshot = $8,
		checks = $9, notes = $10, updated_at = $11
	WHERE id = $1";

const CLEAR_SUBS_SQL: &str = "DELETE FROM app.deal_subs WHERE deal_id = $1";
const CLEAR_LINKS_SQL: &str = "DELETE FROM app.deal_links WHERE deal_id = $1";

const INSERT_SUBS_SQL: &str =
    "INSERT INTO app.deal_subs (deal_id, ref, stage, title, done, position)
	SELECT $1, t.ref, t.stage, t.title, t.done, t.position
	FROM UNNEST($2::text[], $3::text[], $4::text[], $5::bool[], $6::int4[])
		AS t(ref, stage, title, done, position)";

const INSERT_LINKS_SQL: &str = "INSERT INTO app.deal_links (deal_id, ref, label, href, position)
	SELECT $1, t.ref, t.label, t.href, t.position
	FROM UNNEST($2::text[], $3::text[], $4::text[], $5::int4[])
		AS t(ref, label, href, position)";

const DELETE_SQL: &str = "DELETE FROM app.deals WHERE owner_id = $1 AND key = $2";

pub struct PostgresStore {
    pool: PgPool,
}

impl PostgresStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

struct StoredDeal {
    id: Uuid,
    key: String,
    input: DealInput,
    created_at: DateTime<Utc>,
}

fn row_of(row: &PgRow) -> Result<StoredDeal, sqlx::Error> {
    let numbers: Value = row.try_get("numbers")?;
    let snapshot: Value = row.try_get("snapshot")?;
    let checks: Json<BTreeMap<String, bool>> = row.try_get("checks")?;
    Ok(StoredDeal {
        id: row.try_get("id")?,
        key: row.try_get("key")?,
        created_at: row.try_get("created_at")?,
        input: DealInput {
            kind: row.try_get("kind")?,
            stage: row.try_get("stage")?,
            title: row.try_get("title")?,
            sub: row.try_get("sub")?,
            value: row.try_get("value")?,
            numbers,
            snapshot,
            checks: checks.0,
            notes: row.try_get("notes")?,
            subs: Vec::new(),
            links: Vec::new(),
            updated_at: row.try_get("updated_at")?,
        },
    })
}

async fn assemble(
    tx: &mut Transaction<'static, Postgres>,
    rows: Vec<StoredDeal>,
) -> anyhow::Result<Vec<Deal>> {
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let mut subs: HashMap<Uuid, Vec<Sub>> = HashMap::new();
    for row in sqlx::query(SUBS_SQL)
        .bind(&ids)
        .fetch_all(&mut **tx)
        .await?
    {
        subs.entry(row.try_get("deal_id")?).or_default().push(Sub {
            reference: row.try_get("ref")?,
            stage: row.try_get("stage")?,
            title: row.try_get("title")?,
            done: row.try_get("done")?,
        });
    }
    let mut links: HashMap<Uuid, Vec<Link>> = HashMap::new();
    for row in sqlx::query(LINKS_SQL)
        .bind(&ids)
        .fetch_all(&mut **tx)
        .await?
    {
        links
            .entry(row.try_get("deal_id")?)
            .or_default()
            .push(Link {
                reference: row.try_get("ref")?,
                label: row.try_get("label")?,
                href: row.try_get("href")?,
            });
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut input = row.input;
            input.subs = subs.remove(&row.id).unwrap_or_default();
            input.links = links.remove(&row.id).unwrap_or_default();
            Deal {
                key: row.key,
                input,
                created_at: row.created_at,
            }
        })
        .collect())
}

async fn replace_children(
    tx: &mut Transaction<'static, Postgres>,
    deal_id: Uuid,
    input: &DealInput,
) -> anyhow::Result<()> {
    sqlx::query(CLEAR_SUBS_SQL)
        .bind(deal_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query(CLEAR_LINKS_SQL)
        .bind(deal_id)
        .execute(&mut **tx)
        .await?;
    let positions = |count: usize| -> anyhow::Result<Vec<i32>> {
        (0..count)
            .map(|index| i32::try_from(index).context("position"))
            .collect()
    };
    if !input.subs.is_empty() {
        sqlx::query(INSERT_SUBS_SQL)
            .bind(deal_id)
            .bind(
                input
                    .subs
                    .iter()
                    .map(|s| s.reference.clone())
                    .collect::<Vec<_>>(),
            )
            .bind(
                input
                    .subs
                    .iter()
                    .map(|s| s.stage.clone())
                    .collect::<Vec<_>>(),
            )
            .bind(
                input
                    .subs
                    .iter()
                    .map(|s| s.title.clone())
                    .collect::<Vec<_>>(),
            )
            .bind(input.subs.iter().map(|s| s.done).collect::<Vec<_>>())
            .bind(positions(input.subs.len())?)
            .execute(&mut **tx)
            .await?;
    }
    if !input.links.is_empty() {
        sqlx::query(INSERT_LINKS_SQL)
            .bind(deal_id)
            .bind(
                input
                    .links
                    .iter()
                    .map(|l| l.reference.clone())
                    .collect::<Vec<_>>(),
            )
            .bind(
                input
                    .links
                    .iter()
                    .map(|l| l.label.clone())
                    .collect::<Vec<_>>(),
            )
            .bind(
                input
                    .links
                    .iter()
                    .map(|l| l.href.clone())
                    .collect::<Vec<_>>(),
            )
            .bind(positions(input.links.len())?)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

#[async_trait]
impl DealStore for PostgresStore {
    async fn list(&self, owner: Uuid, limit: i64) -> anyhow::Result<Vec<Deal>> {
        let mut tx = db::user_tx(&self.pool, owner).await?;
        let rows = sqlx::query(LIST_SQL)
            .bind(owner)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?
            .iter()
            .map(row_of)
            .collect::<Result<Vec<_>, _>>()?;
        let deals = assemble(&mut tx, rows).await?;
        tx.commit().await?;
        Ok(deals)
    }

    async fn save(
        &self,
        owner: Uuid,
        key: &str,
        input: &DealInput,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Outcome> {
        let mut tx = db::user_tx(&self.pool, owner).await?;
        sqlx::query(LOCK_SQL)
            .bind(owner.to_string())
            .execute(&mut *tx)
            .await?;
        let existing = sqlx::query(FIND_SQL)
            .bind(owner)
            .bind(key)
            .fetch_optional(&mut *tx)
            .await?
            .as_ref()
            .map(row_of)
            .transpose()?;
        let (id, created_at) = match existing {
            Some(found) if found.input.updated_at > input.updated_at => {
                let stale = assemble(&mut tx, vec![found]).await?.remove(0);
                tx.commit().await?;
                return Ok(Outcome::Stale(stale));
            }
            Some(found) => {
                sqlx::query(UPDATE_SQL)
                    .bind(found.id)
                    .bind(&input.kind)
                    .bind(&input.stage)
                    .bind(&input.title)
                    .bind(&input.sub)
                    .bind(&input.value)
                    .bind(&input.numbers)
                    .bind(&input.snapshot)
                    .bind(Json(&input.checks))
                    .bind(&input.notes)
                    .bind(input.updated_at)
                    .execute(&mut *tx)
                    .await?;
                (found.id, found.created_at)
            }
            None => {
                let count: i64 = sqlx::query_scalar(COUNT_SQL)
                    .bind(owner)
                    .fetch_one(&mut *tx)
                    .await?;
                if count >= i64::try_from(MAX_DEALS)? {
                    tx.commit().await?;
                    return Ok(Outcome::Full);
                }
                let id: Uuid = sqlx::query_scalar(INSERT_SQL)
                    .bind(owner)
                    .bind(key)
                    .bind(&input.kind)
                    .bind(&input.stage)
                    .bind(&input.title)
                    .bind(&input.sub)
                    .bind(&input.value)
                    .bind(&input.numbers)
                    .bind(&input.snapshot)
                    .bind(Json(&input.checks))
                    .bind(&input.notes)
                    .bind(now)
                    .bind(input.updated_at)
                    .fetch_one(&mut *tx)
                    .await?;
                (id, now)
            }
        };
        replace_children(&mut tx, id, input).await?;
        tx.commit().await?;
        Ok(Outcome::Stored(Deal {
            key: key.to_string(),
            input: input.clone(),
            created_at,
        }))
    }

    async fn delete(&self, owner: Uuid, key: &str) -> anyhow::Result<bool> {
        let mut tx = db::user_tx(&self.pool, owner).await?;
        let result = sqlx::query(DELETE_SQL)
            .bind(owner)
            .bind(key)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(result.rows_affected() > 0)
    }
}
