use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::application::Store;
use crate::domain::{Answer, Counts, Error, MAX_REASONS, Poll, PollRecord, Property, Reason};

macro_rules! poll_query {
    ($filter:literal) => {
        concat!(
            "
	SELECT p.id, p.market, p.prompt, p.listing_id, p.image, p.image_alt, p.price,
	       p.original_price, p.specs, p.created_at, p.closes_at, pr.handle, pr.avatar_url,
	       c.buy, c.pass, c.counter, COALESCE(m.answer, ''), COALESCE(m.reason, '')
	FROM app.deal_polls p
	JOIN app.profiles pr ON pr.id = p.author_id
	CROSS JOIN LATERAL (
	    SELECT count(*) FILTER (WHERE v.answer = 'buy') AS buy,
	           count(*) FILTER (WHERE v.answer = 'pass') AS pass,
	           count(*) FILTER (WHERE v.answer = 'counter') AS counter
	    FROM app.deal_poll_votes v WHERE v.poll_id = p.id
	) c
	LEFT JOIN app.deal_poll_votes m ON m.poll_id = p.id AND m.account_id = $1::uuid",
            $filter
        )
    };
}

const LIST_POLLS: &str = poll_query!(
    "
			WHERE ($2 = '' OR p.market = $2)
			ORDER BY p.created_at DESC, p.id DESC
			LIMIT $3"
);
const GET_POLL: &str = poll_query!(" WHERE p.id = $2");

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

    async fn list_polls(
        &self,
        viewer: Option<Uuid>,
        market: &str,
        limit: i64,
    ) -> Result<Vec<Poll>, sqlx::Error> {
        let mut tx = self.viewer_tx(viewer).await?;
        let rows = sqlx::query(LIST_POLLS)
            .bind(viewer)
            .bind(market)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
        let polls = with_reasons(&mut tx, rows).await?;
        tx.commit().await?;
        Ok(polls)
    }

    async fn find_polls(&self, viewer: Option<Uuid>, id: Uuid) -> Result<Vec<Poll>, sqlx::Error> {
        let mut tx = self.viewer_tx(viewer).await?;
        let rows = sqlx::query(GET_POLL)
            .bind(viewer)
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
        let polls = with_reasons(&mut tx, rows).await?;
        tx.commit().await?;
        Ok(polls)
    }

    async fn insert_poll(&self, record: &PollRecord) -> Result<(), Error> {
        let mut tx = db::user_tx(&self.pool, record.author_id)
            .await
            .map_err(failed)?;
        require_profile(&mut tx, record.author_id).await?;
        sqlx::query(
            "
			INSERT INTO app.deal_polls (id, author_id, market, prompt, listing_id, image, image_alt,
			                           price, original_price, specs, created_at, closes_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(record.id)
        .bind(record.author_id)
        .bind(&record.market)
        .bind(&record.prompt)
        .bind(&record.property.listing_id)
        .bind(&record.property.image)
        .bind(&record.property.image_alt)
        .bind(record.property.price)
        .bind(record.property.original_price)
        .bind(&record.property.specs)
        .bind(record.created)
        .bind(record.closes)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    async fn delete_poll(&self, actor: Uuid, id: Uuid) -> Result<u64, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let deleted = sqlx::query("DELETE FROM app.deal_polls WHERE id = $1 AND author_id = $2")
            .bind(id)
            .bind(actor)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(deleted)
    }

    async fn upsert_vote(
        &self,
        actor: Uuid,
        id: Uuid,
        answer: Answer,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut tx = db::user_tx(&self.pool, actor).await.map_err(failed)?;
        require_open(&mut tx, id, at).await?;
        sqlx::query(
            "
			INSERT INTO app.deal_poll_votes (poll_id, account_id, answer, created_at, updated_at)
			VALUES ($1, $2, $3, $4, $4)
			ON CONFLICT (poll_id, account_id) DO UPDATE
			   SET answer = EXCLUDED.answer,
			       reason = CASE WHEN app.deal_poll_votes.answer = EXCLUDED.answer
			                     THEN app.deal_poll_votes.reason ELSE '' END,
			       updated_at = EXCLUDED.updated_at",
        )
        .bind(id)
        .bind(actor)
        .bind(answer.as_str())
        .bind(at)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    async fn delete_vote(&self, actor: Uuid, id: Uuid, at: DateTime<Utc>) -> Result<(), Error> {
        let mut tx = db::user_tx(&self.pool, actor).await.map_err(failed)?;
        require_open(&mut tx, id, at).await?;
        sqlx::query("DELETE FROM app.deal_poll_votes WHERE poll_id = $1 AND account_id = $2")
            .bind(id)
            .bind(actor)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    async fn update_reason(
        &self,
        actor: Uuid,
        id: Uuid,
        text: &str,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut tx = db::user_tx(&self.pool, actor).await.map_err(failed)?;
        require_open(&mut tx, id, at).await?;
        if !text.is_empty() {
            require_profile(&mut tx, actor).await?;
        }
        let updated = sqlx::query(
            "
			UPDATE app.deal_poll_votes SET reason = $3, updated_at = $4
			WHERE poll_id = $1 AND account_id = $2",
        )
        .bind(id)
        .bind(actor)
        .bind(text)
        .bind(at)
        .execute(&mut *tx)
        .await
        .map_err(failed)?
        .rows_affected();
        if updated == 0 {
            return Err(Error::NoVote);
        }
        tx.commit().await.map_err(failed)
    }
}

#[async_trait]
impl Store for PostgresStore {
    async fn list(
        &self,
        viewer: Option<Uuid>,
        market: &str,
        limit: i64,
    ) -> Result<Vec<Poll>, Error> {
        self.list_polls(viewer, market, limit)
            .await
            .map_err(|error| during("list deal polls", failed(error)))
    }

    async fn get(&self, viewer: Option<Uuid>, id: Uuid) -> Result<Poll, Error> {
        self.find_polls(viewer, id)
            .await
            .map_err(|error| during("get deal poll", failed(error)))?
            .into_iter()
            .next()
            .ok_or(Error::NotFound)
    }

    async fn create(&self, record: &PollRecord) -> Result<(), Error> {
        self.insert_poll(record)
            .await
            .map_err(|error| during("create deal poll", error))
    }

    async fn delete(&self, actor: Uuid, id: Uuid) -> Result<(), Error> {
        let deleted = self
            .delete_poll(actor, id)
            .await
            .map_err(|error| during("delete deal poll", failed(error)))?;
        if deleted == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    async fn vote(
        &self,
        actor: Uuid,
        id: Uuid,
        answer: Answer,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        self.upsert_vote(actor, id, answer, at)
            .await
            .map_err(|error| during("vote on deal poll", error))
    }

    async fn unvote(&self, actor: Uuid, id: Uuid, at: DateTime<Utc>) -> Result<(), Error> {
        self.delete_vote(actor, id, at)
            .await
            .map_err(|error| during("unvote deal poll", error))
    }

    async fn set_reason(
        &self,
        actor: Uuid,
        id: Uuid,
        text: &str,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        self.update_reason(actor, id, text, at)
            .await
            .map_err(|error| during("save deal poll reason", error))
    }
}

fn failed(error: sqlx::Error) -> Error {
    Error::Store(error.into())
}

fn during(action: &'static str, error: Error) -> Error {
    match error {
        Error::Store(source) => Error::Store(source.context(action)),
        other => other,
    }
}

async fn require_open(
    connection: &mut PgConnection,
    id: Uuid,
    at: DateTime<Utc>,
) -> Result<(), Error> {
    let closes: DateTime<Utc> =
        sqlx::query_scalar("SELECT closes_at FROM app.deal_polls WHERE id = $1")
            .bind(id)
            .fetch_optional(connection)
            .await
            .map_err(failed)?
            .ok_or(Error::NotFound)?;
    if at >= closes {
        return Err(Error::Closed);
    }
    Ok(())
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

fn poll_from_row(row: &PgRow) -> Result<Poll, sqlx::Error> {
    Ok(Poll {
        id: row.try_get(0)?,
        market: row.try_get(1)?,
        prompt: row.try_get(2)?,
        property: Property {
            listing_id: row.try_get(3)?,
            image: row.try_get(4)?,
            image_alt: row.try_get(5)?,
            price: row.try_get::<i32, _>(6)?.into(),
            original_price: row.try_get::<i32, _>(7)?.into(),
            specs: row.try_get(8)?,
        },
        created_at: row.try_get(9)?,
        closes_at: row.try_get(10)?,
        author_handle: row.try_get(11)?,
        author_avatar: row.try_get(12)?,
        counts: Counts {
            buy: row.try_get(13)?,
            pass: row.try_get(14)?,
            counter: row.try_get(15)?,
        },
        mine: Answer::from_stored(row.try_get(16)?),
        my_reason: row.try_get(17)?,
        reasons: Vec::new(),
    })
}

async fn with_reasons(
    connection: &mut PgConnection,
    rows: Vec<PgRow>,
) -> Result<Vec<Poll>, sqlx::Error> {
    let mut polls = rows
        .iter()
        .map(poll_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    if polls.is_empty() {
        return Ok(polls);
    }
    let ids: Vec<Uuid> = polls.iter().map(|poll| poll.id).collect();
    let index: HashMap<Uuid, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let reasons = sqlx::query(
        "
		SELECT r.poll_id, r.account_id, pr.handle, pr.avatar_url, r.answer, r.reason, r.updated_at
		FROM (
		    SELECT v.*, row_number() OVER (PARTITION BY v.poll_id ORDER BY v.updated_at DESC) AS rank
		    FROM app.deal_poll_votes v
		    WHERE v.poll_id = ANY($1) AND v.reason <> ''
		) r
		JOIN app.profiles pr ON pr.id = r.account_id
		WHERE r.rank <= $2
		ORDER BY r.poll_id, r.updated_at DESC",
    )
    .bind(&ids)
    .bind(MAX_REASONS)
    .fetch_all(connection)
    .await?;
    for row in &reasons {
        let poll_id: Uuid = row.try_get(0)?;
        let reason = Reason {
            account_id: row.try_get(1)?,
            handle: row.try_get(2)?,
            avatar_url: row.try_get(3)?,
            answer: Answer::from_stored(row.try_get(4)?),
            text: row.try_get(5)?,
            at: row.try_get(6)?,
        };
        if let Some(&position) = index.get(&poll_id) {
            polls[position].reasons.push(reason);
        }
    }
    Ok(polls)
}
