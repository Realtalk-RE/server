use anyhow::{Context, anyhow};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};

use crate::application::{Follow, PostReader, PostStore};
use crate::domain::{Entry, Platform, Post};

const MAX_ROWS: i64 = 1000;

pub struct PostgresPostStore {
    pool: PgPool,
}

impl PostgresPostStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

struct FollowColumns {
    platforms: Vec<&'static str>,
    handles: Vec<String>,
    since: Vec<DateTime<Utc>>,
}

fn columns(follows: &[Follow]) -> FollowColumns {
    FollowColumns {
        platforms: follows.iter().map(|one| one.platform.as_str()).collect(),
        handles: follows.iter().map(|one| one.handle.clone()).collect(),
        since: follows.iter().map(|one| one.since).collect(),
    }
}

fn to_post(row: &PgRow) -> anyhow::Result<Post> {
    let platform: &str = row.try_get("platform")?;
    Ok(Post {
        platform: Platform::parse(platform)
            .ok_or_else(|| anyhow!("unknown platform {platform:?}"))?,
        handle: row.try_get("handle")?,
        creator_id: row.try_get("creator_id")?,
        entry: Entry {
            id: row.try_get("external_id")?,
            title: row.try_get("title")?,
            text: row.try_get("excerpt")?,
            url: row.try_get("url")?,
            image_url: row.try_get("image_url")?,
            published_at: row.try_get("published_at")?,
        },
    })
}

#[async_trait]
impl PostStore for PostgresPostStore {
    async fn replace(
        &self,
        platform: Platform,
        handle: &str,
        posts: &[Post],
        fetched_at: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let texts =
            |pick: fn(&Post) -> &String| posts.iter().map(pick).cloned().collect::<Vec<_>>();
        let mut tx = self.pool.begin().await.context("begin creator posts")?;
        sqlx::query("DELETE FROM app.creator_posts WHERE platform = $1 AND handle = $2")
            .bind(platform.as_str())
            .bind(handle)
            .execute(&mut *tx)
            .await
            .context("clear creator posts")?;
        sqlx::query(
            "
		INSERT INTO app.creator_posts
			(platform, handle, external_id, creator_id, title, excerpt, url, image_url, published_at, fetched_at)
		SELECT $1, $2, p.external_id, p.creator_id, p.title, p.excerpt, p.url, p.image_url, p.published_at, $10
		FROM unnest($3::text[], $4::text[], $5::text[], $6::text[], $7::text[], $8::text[], $9::timestamptz[])
			AS p (external_id, creator_id, title, excerpt, url, image_url, published_at)
		ON CONFLICT (platform, handle, external_id) DO NOTHING",
        )
        .bind(platform.as_str())
        .bind(handle)
        .bind(texts(|post| &post.entry.id))
        .bind(texts(|post| &post.creator_id))
        .bind(texts(|post| &post.entry.title))
        .bind(texts(|post| &post.entry.text))
        .bind(texts(|post| &post.entry.url))
        .bind(texts(|post| &post.entry.image_url))
        .bind(
            posts
                .iter()
                .map(|post| post.entry.published_at)
                .collect::<Vec<_>>(),
        )
        .bind(fetched_at)
        .execute(&mut *tx)
        .await
        .context("save creator posts")?;
        tx.commit().await.context("commit creator posts")
    }

    async fn prune(&self, follows: &[Follow]) -> anyhow::Result<u64> {
        let follow = columns(follows);
        let gone = sqlx::query(
            "
		DELETE FROM app.creator_posts p
		WHERE NOT EXISTS (
			SELECT 1
			FROM unnest($1::text[], $2::text[], $3::timestamptz[]) AS f (platform, handle, since)
			WHERE f.platform = p.platform AND f.handle = p.handle AND p.published_at > f.since
		)",
        )
        .bind(follow.platforms)
        .bind(follow.handles)
        .bind(follow.since)
        .execute(&self.pool)
        .await
        .context("prune creator posts")?;
        Ok(gone.rows_affected())
    }
}

#[async_trait]
impl PostReader for PostgresPostStore {
    async fn newest(&self, follows: &[Follow], per_account: i64) -> anyhow::Result<Vec<Post>> {
        let follow = columns(follows);
        sqlx::query(
            "
		SELECT p.platform, p.handle, p.external_id, p.creator_id, p.title, p.excerpt, p.url, p.image_url,
			p.published_at
		FROM unnest($1::text[], $2::text[], $3::timestamptz[]) AS f (platform, handle, since)
		CROSS JOIN LATERAL (
			SELECT c.platform, c.handle, c.external_id, c.creator_id, c.title, c.excerpt, c.url, c.image_url,
				c.published_at
			FROM app.creator_posts c
			WHERE c.platform = f.platform AND c.handle = f.handle AND c.published_at > f.since
			ORDER BY c.published_at DESC, c.external_id
			LIMIT $4
		) p
		ORDER BY p.published_at DESC, p.platform, p.handle, p.external_id
		LIMIT $5",
        )
        .bind(follow.platforms)
        .bind(follow.handles)
        .bind(follow.since)
        .bind(per_account)
        .bind(MAX_ROWS)
        .fetch_all(&self.pool)
        .await
        .context("read creator posts")?
        .iter()
        .map(to_post)
        .collect()
    }
}
