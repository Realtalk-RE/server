use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::application::Store;
use crate::domain::{
    Error, Invite, Person, Pro, Search, SearchResult, Squad, Status, like_pattern,
};

const FOREIGN_KEY_VIOLATION: &str = "23503";
const UNIQUE_VIOLATION: &str = "23505";
const CHECK_VIOLATION: &str = "23514";

pub struct PostgresSquadStore {
    pool: PgPool,
}

impl PostgresSquadStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn read_pro(&self, actor: Uuid) -> Result<Option<Pro>, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let row = sqlx::query("SELECT id, role, name, market FROM app.pros WHERE id = $1")
            .bind(actor)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        row.map(|row| {
            Ok(Pro {
                id: row.try_get(0)?,
                role: row.try_get(1)?,
                name: row.try_get(2)?,
                market: row.try_get(3)?,
            })
        })
        .transpose()
    }

    async fn upsert_pro(
        &self,
        actor: Uuid,
        pro: &Pro,
        now: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        sqlx::query(
            "
			INSERT INTO app.pros (id, role, name, market, created_at, updated_at)
			VALUES ($1, $2, $3, $4, $5, $5)
			ON CONFLICT (id) DO UPDATE
			   SET role = EXCLUDED.role, name = EXCLUDED.name, market = EXCLUDED.market,
			       updated_at = EXCLUDED.updated_at",
        )
        .bind(actor)
        .bind(&pro.role)
        .bind(&pro.name)
        .bind(&pro.market)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    async fn delete_pro(&self, actor: Uuid) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        sqlx::query("DELETE FROM app.pros WHERE id = $1")
            .bind(actor)
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }

    async fn find_pros(
        &self,
        actor: Uuid,
        search: &Search,
    ) -> Result<Vec<SearchResult>, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let rows = sqlx::query(
            "
			SELECT p.id, p.name, p.role, p.market, COALESCE(profile.avatar_url, ''),
			       invite.id, invite.status
			FROM app.pros p
			LEFT JOIN app.profiles profile ON profile.id = p.id
			LEFT JOIN app.squad_invites invite ON invite.pro_id = p.id AND invite.owner_id = $1
			WHERE p.id <> $1
			  AND (NULLIF($2, '') IS NULL OR p.role = $2)
			  AND (p.name ILIKE $3 OR p.market ILIKE $3 OR profile.handle ILIKE $3)
			ORDER BY lower(p.name), p.id
			LIMIT $4",
        )
        .bind(actor)
        .bind(&search.role)
        .bind(like_pattern(&search.words))
        .bind(search.limit)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        rows.iter()
            .map(|row| {
                let invite_id: Option<Uuid> = row.try_get(5)?;
                let status: Option<String> = row.try_get(6)?;
                Ok(SearchResult {
                    person: Person {
                        id: row.try_get(0)?,
                        name: row.try_get(1)?,
                        role: row.try_get(2)?,
                        market: row.try_get(3)?,
                        avatar_url: row.try_get(4)?,
                    },
                    invite: invite_id.zip(status.as_deref().and_then(Status::parse)),
                })
            })
            .collect()
    }

    async fn read_squad(&self, actor: Uuid, limit: i64) -> Result<Squad, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let rows = sqlx::query(
            "
			SELECT invite.id, invite.status, invite.created_at, invite.responded_at,
			       invite.owner_id = $1 AS mine,
			       CASE WHEN invite.owner_id = $1 THEN invite.pro_id ELSE invite.owner_id END,
			       CASE WHEN invite.owner_id = $1 THEN pro.name
			            ELSE COALESCE(owner_pro.name, '@' || owner_profile.handle, 'A RealTalk member') END,
			       CASE WHEN invite.owner_id = $1 THEN pro.role ELSE COALESCE(owner_pro.role, '') END,
			       CASE WHEN invite.owner_id = $1 THEN pro.market ELSE COALESCE(owner_pro.market, '') END,
			       CASE WHEN invite.owner_id = $1 THEN COALESCE(pro_profile.avatar_url, '')
			            ELSE COALESCE(owner_profile.avatar_url, '') END
			FROM app.squad_invites invite
			JOIN app.pros pro ON pro.id = invite.pro_id
			LEFT JOIN app.profiles pro_profile ON pro_profile.id = invite.pro_id
			LEFT JOIN app.pros owner_pro ON owner_pro.id = invite.owner_id
			LEFT JOIN app.profiles owner_profile ON owner_profile.id = invite.owner_id
			WHERE invite.owner_id = $1 OR (invite.pro_id = $1 AND invite.status <> 'declined')
			ORDER BY invite.created_at DESC, invite.id
			LIMIT $2",
        )
        .bind(actor)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        let mut squad = Squad::default();
        for row in &rows {
            let mine: bool = row.try_get(4)?;
            let invite = invite_from_row(row)?;
            let list = match (mine, invite.status) {
                (true, Status::Accepted) => &mut squad.members,
                (true, _) => &mut squad.sent,
                (false, Status::Pending) => &mut squad.received,
                (false, _) => &mut squad.joined,
            };
            list.push(invite);
        }
        Ok(squad)
    }

    async fn insert_invite(
        &self,
        actor: Uuid,
        id: Uuid,
        pro_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        sqlx::query(
            "
			INSERT INTO app.squad_invites (id, owner_id, pro_id, status, created_at)
			VALUES ($1, $2, $3, 'pending', $4)",
        )
        .bind(id)
        .bind(actor)
        .bind(pro_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    async fn update_status(
        &self,
        actor: Uuid,
        invite_id: Uuid,
        status: Status,
        now: DateTime<Utc>,
    ) -> Result<u64, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let result = sqlx::query(
            "
			UPDATE app.squad_invites
			   SET status = $3, responded_at = $4
			 WHERE id = $1 AND pro_id = $2 AND status = 'pending'",
        )
        .bind(invite_id)
        .bind(actor)
        .bind(status.as_str())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(result.rows_affected())
    }

    async fn delete_invite(&self, actor: Uuid, invite_id: Uuid) -> Result<u64, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let result = sqlx::query(
            "DELETE FROM app.squad_invites WHERE id = $1 AND (owner_id = $2 OR pro_id = $2)",
        )
        .bind(invite_id)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(result.rows_affected())
    }
}

fn invite_from_row(row: &PgRow) -> Result<Invite, sqlx::Error> {
    let status: String = row.try_get(1)?;
    Ok(Invite {
        id: row.try_get(0)?,
        status: Status::parse(&status).unwrap_or(Status::Pending),
        created_at: row.try_get(2)?,
        responded_at: row.try_get(3)?,
        person: Person {
            id: row.try_get(5)?,
            name: row.try_get(6)?,
            role: row.try_get(7)?,
            market: row.try_get(8)?,
            avatar_url: row.try_get(9)?,
        },
    })
}

fn classify(error: sqlx::Error, action: &'static str, missing: Error) -> Error {
    match db::error_code(&error).as_deref() {
        Some(FOREIGN_KEY_VIOLATION) => missing,
        Some(UNIQUE_VIOLATION) => Error::Duplicate,
        Some(CHECK_VIOLATION) => Error::Invalid("that invite isn't allowed"),
        _ => Error::Store(anyhow::Error::new(error).context(action)),
    }
}

#[async_trait]
impl Store for PostgresSquadStore {
    async fn pro(&self, actor: Uuid) -> Result<Option<Pro>, Error> {
        Ok(self.read_pro(actor).await.context("read pro listing")?)
    }

    async fn save_pro(&self, actor: Uuid, pro: &Pro, now: DateTime<Utc>) -> Result<(), Error> {
        self.upsert_pro(actor, pro, now)
            .await
            .map_err(|error| classify(error, "save pro listing", Error::ProfileMissing))
    }

    async fn remove_pro(&self, actor: Uuid) -> Result<(), Error> {
        Ok(self.delete_pro(actor).await.context("remove pro listing")?)
    }

    async fn search(&self, actor: Uuid, search: &Search) -> Result<Vec<SearchResult>, Error> {
        Ok(self.find_pros(actor, search).await.context("search pros")?)
    }

    async fn squad(&self, actor: Uuid, limit: i64) -> Result<Squad, Error> {
        Ok(self.read_squad(actor, limit).await.context("read squad")?)
    }

    async fn invite(
        &self,
        actor: Uuid,
        id: Uuid,
        pro_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), Error> {
        self.insert_invite(actor, id, pro_id, now)
            .await
            .map_err(|error| classify(error, "send squad invite", Error::NotFound))
    }

    async fn respond(
        &self,
        actor: Uuid,
        invite_id: Uuid,
        status: Status,
        now: DateTime<Utc>,
    ) -> Result<(), Error> {
        match self
            .update_status(actor, invite_id, status, now)
            .await
            .context("answer squad invite")?
        {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    async fn remove_invite(&self, actor: Uuid, invite_id: Uuid) -> Result<(), Error> {
        match self
            .delete_invite(actor, invite_id)
            .await
            .context("remove squad invite")?
        {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }
}
