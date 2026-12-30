use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use sqlx::postgres::{PgArguments, PgRow};
use sqlx::query::Query;
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::application::ForumStore;
use crate::domain::*;

const UNIQUE_VIOLATION: &str = "23505";
const FOREIGN_KEY_VIOLATION: &str = "23503";
const RLS_VIOLATION: &str = "42501";

macro_rules! post_columns {
    () => {
        "
	SELECT p.id, p.author_id, p.parent_id, p.article_id, p.episode_id, pr.handle, pr.avatar_url,
	       p.category, p.city_label, p.sentiment, p.body, p.embed,
	       p.created_at, p.updated_at,
	       rc.likes, rc.bulls, rc.bears, COALESCE(rc.mine, ''),
	       (SELECT count(*) FROM app.posts c WHERE c.parent_id = p.id),
	       rp.total, COALESCE(rp.mine, false),
	       (SELECT count(*) FROM app.shares s WHERE s.post_id = p.id),
	       (SELECT count(*) FROM app.post_views v WHERE v.post_id = p.id),
	       EXISTS (SELECT 1 FROM app.follows f WHERE f.follower_id = $1::uuid AND f.followee_id = p.author_id)
	FROM app.posts p
	JOIN app.profiles pr ON pr.id = p.author_id
	CROSS JOIN LATERAL (
	    SELECT count(*) FILTER (WHERE r.kind = 'like') AS likes,
	           count(*) FILTER (WHERE r.kind = 'bull') AS bulls,
	           count(*) FILTER (WHERE r.kind = 'bear') AS bears,
	           max(r.kind) FILTER (WHERE r.account_id = $1::uuid) AS mine
	    FROM app.reactions r WHERE r.post_id = p.id
	) rc
	CROSS JOIN LATERAL (
	    SELECT count(*) AS total, bool_or(x.account_id = $1::uuid) AS mine
	    FROM app.reposts x WHERE x.post_id = p.id
	) rp"
    };
}

macro_rules! top_order {
    () => {
        "
	 ORDER BY (rc.likes + rc.bulls + rc.bears + rp.total
	           + (SELECT count(*) FROM app.posts c WHERE c.parent_id = p.id)) DESC,
	          p.created_at DESC, p.id DESC"
    };
}

macro_rules! latest_order {
    () => {
        "
	 ORDER BY p.created_at DESC, p.id DESC"
    };
}

macro_rules! top_level_page {
    ($column:literal, $order:ident) => {
        concat!(
            post_columns!(),
            "
			 WHERE p.",
            $column,
            " = $2 AND p.parent_id IS NULL",
            $order!(),
            "
			 LIMIT $3 OFFSET $4"
        )
    };
}

macro_rules! member_columns {
    () => {
        "
		SELECT pr.handle, pr.avatar_url, pr.display_name, pr.bio,
		       (SELECT count(*) FROM app.follows f WHERE f.followee_id = pr.id),
		       (SELECT count(*) FROM app.follows f WHERE f.follower_id = pr.id),
		       EXISTS (SELECT 1 FROM app.follows f WHERE f.follower_id = $1::uuid AND f.followee_id = pr.id),
		       COALESCE(pro.role, ''), COALESCE(pro.market, '')"
    };
}

macro_rules! follow_list {
    ($listed:literal, $listing:literal) => {
        concat!(
            member_columns!(),
            "
			 FROM app.follows fl
			 JOIN app.profiles pr ON pr.id = fl.",
            $listed,
            "
			 LEFT JOIN app.pros pro ON pro.id = pr.id
			 WHERE fl.",
            $listing,
            " = (SELECT id FROM app.profiles WHERE handle = $2)
			 ORDER BY fl.created_at DESC, fl.id DESC
			 LIMIT $3 OFFSET $4"
        )
    };
}

type PostQuery<'q> = Query<'q, Postgres, PgArguments>;
type Tx = Transaction<'static, Postgres>;

enum TxError {
    Domain(ForumError),
    Sql(sqlx::Error),
}

impl From<ForumError> for TxError {
    fn from(error: ForumError) -> Self {
        Self::Domain(error)
    }
}

impl From<sqlx::Error> for TxError {
    fn from(error: sqlx::Error) -> Self {
        Self::Sql(error)
    }
}

impl TxError {
    fn has_code(&self, code: &str) -> bool {
        matches!(self, Self::Sql(error) if db::error_code(error).as_deref() == Some(code))
    }

    fn wrap(self, action: &'static str) -> ForumError {
        let cause = match self {
            Self::Domain(error) => anyhow::Error::new(error),
            Self::Sql(error) => anyhow::Error::new(error),
        };
        ForumError::Internal(cause.context(action))
    }
}

fn owned_write(action: &'static str, result: Result<(), TxError>) -> Result<(), ForumError> {
    match result {
        Ok(()) => Ok(()),
        Err(TxError::Domain(
            error @ (ForumError::NotFound
            | ForumError::Forbidden
            | ForumError::PollClosed
            | ForumError::InvalidPoll(_)),
        )) => Err(error),
        Err(error) if error.has_code(FOREIGN_KEY_VIOLATION) => Err(ForumError::NotFound),
        Err(error) => Err(error.wrap(action)),
    }
}

fn follow_write(
    action: &'static str,
    result: Result<FollowState, TxError>,
) -> Result<FollowState, ForumError> {
    match result {
        Ok(state) => Ok(state),
        Err(TxError::Domain(
            error @ (ForumError::NotFound | ForumError::SelfFollow | ForumError::ProfileMissing),
        )) => Err(error),
        Err(error) if error.has_code(FOREIGN_KEY_VIOLATION) => Err(ForumError::NotFound),
        Err(error) => Err(error.wrap(action)),
    }
}

fn member_list_read(
    action: &'static str,
    result: Result<Vec<Member>, TxError>,
) -> Result<Vec<Member>, ForumError> {
    match result {
        Ok(members) => Ok(members),
        Err(TxError::Domain(error @ ForumError::NotFound)) => Err(error),
        Err(error) => Err(error.wrap(action)),
    }
}

fn handle_write(action: &'static str, result: Result<(), TxError>) -> Result<(), ForumError> {
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.has_code(UNIQUE_VIOLATION) => {
            Err(ForumError::HandleTaken(Detail::default()))
        }
        Err(error) => Err(error.wrap(action)),
    }
}

pub struct PostgresForumStore {
    pool: PgPool,
}

impl PostgresForumStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn user_tx(&self, user_id: Uuid) -> Result<Tx, sqlx::Error> {
        db::user_tx(&self.pool, user_id).await
    }

    async fn viewer_tx(&self, viewer: Option<Uuid>) -> Result<Tx, sqlx::Error> {
        match viewer {
            Some(viewer) => self.user_tx(viewer).await,
            None => self.pool.begin_with("BEGIN READ ONLY").await,
        }
    }

    async fn write(&self, actor: Uuid, query: PostQuery<'_>) -> Result<(), TxError> {
        let mut tx = self.user_tx(actor).await?;
        query.execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn fetch_posts(
        &self,
        viewer: Option<Uuid>,
        query: PostQuery<'_>,
    ) -> Result<Vec<Post>, sqlx::Error> {
        let mut tx = self.viewer_tx(viewer).await?;
        let posts = query_posts(&mut tx, viewer, query).await?;
        tx.commit().await?;
        Ok(posts)
    }

    async fn list(
        &self,
        action: &'static str,
        viewer: Option<Uuid>,
        query: PostQuery<'_>,
    ) -> Result<Vec<Post>, ForumError> {
        self.fetch_posts(viewer, query)
            .await
            .map_err(|error| TxError::Sql(error).wrap(action))
    }

    async fn insert_all(
        &self,
        actor: Uuid,
        posts: &[PostRecord],
        poll: Option<&PollRecord>,
    ) -> Result<(), TxError> {
        let mut tx = self.user_tx(actor).await?;
        let has_profile: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM app.profiles WHERE id = $1)")
                .bind(actor)
                .fetch_one(&mut *tx)
                .await?;
        if !has_profile {
            return Err(ForumError::ProfileMissing.into());
        }
        for post in posts {
            insert_post(&mut tx, post).await?;
        }
        if let Some(poll) = poll {
            insert_poll(&mut tx, poll).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn owned_post_write(
        &self,
        actor: Uuid,
        post_id: Uuid,
        query: PostQuery<'_>,
    ) -> Result<(), TxError> {
        let mut tx = self.user_tx(actor).await?;
        require_author(&mut tx, actor, post_id).await?;
        if query.execute(&mut *tx).await?.rows_affected() == 0 {
            return Err(ForumError::NotFound.into());
        }
        tx.commit().await?;
        Ok(())
    }

    async fn upsert_vote(
        &self,
        actor: Uuid,
        vote_id: Uuid,
        poll_id: Uuid,
        option_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<(), TxError> {
        let mut tx = self.user_tx(actor).await?;
        require_open_poll(&mut tx, poll_id, at).await?;
        let inserted = sqlx::query(
            "INSERT INTO app.poll_votes (id, poll_id, option_id, account_id) VALUES ($1, $2, $3, $4)
			 ON CONFLICT (poll_id, account_id) DO UPDATE SET option_id = EXCLUDED.option_id, created_at = now()",
        )
        .bind(vote_id)
        .bind(poll_id)
        .bind(option_id)
        .bind(actor)
        .execute(&mut *tx)
        .await
        .map_err(TxError::Sql);
        match inserted {
            Err(error) if error.has_code(FOREIGN_KEY_VIOLATION) => {
                return Err(ForumError::invalid_poll("that option isn't in this poll").into());
            }
            other => other?,
        };
        tx.commit().await?;
        Ok(())
    }

    async fn remove_vote(
        &self,
        actor: Uuid,
        poll_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<(), TxError> {
        let mut tx = self.user_tx(actor).await?;
        require_open_poll(&mut tx, poll_id, at).await?;
        sqlx::query("DELETE FROM app.poll_votes WHERE poll_id = $1 AND account_id = $2")
            .bind(poll_id)
            .bind(actor)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn read_profile(&self, account_id: Uuid) -> Result<Option<Profile>, sqlx::Error> {
        let mut tx = self.user_tx(account_id).await?;
        let row = sqlx::query(
            "SELECT handle, avatar_url, display_name, bio, location,
			        COALESCE((SELECT extract(epoch FROM b.updated_at)::bigint FROM app.profile_banners b WHERE b.profile_id = app.profiles.id), 0),
			        COALESCE(instagram, ''), COALESCE(linkedin, ''), COALESCE(x, ''), COALESCE(youtube, ''), COALESCE(website, '')
			 FROM app.profiles WHERE id = $1",
        )
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let profile = Profile {
            account_id,
            handle: row.try_get(0)?,
            avatar_url: row.try_get(1)?,
            display_name: row.try_get(2)?,
            bio: row.try_get(3)?,
            location: row.try_get(4)?,
            banner_version: row.try_get(5)?,
            instagram: row.try_get(6)?,
            linkedin: row.try_get(7)?,
            x: row.try_get(8)?,
            youtube: row.try_get(9)?,
            website: row.try_get(10)?,
        };
        tx.commit().await?;
        Ok(Some(profile))
    }

    async fn read_public_profile(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
    ) -> Result<Option<PublicProfile>, sqlx::Error> {
        let mut tx = self.viewer_tx(viewer).await?;
        let row = sqlx::query(
            "SELECT pr.handle, pr.avatar_url, pr.display_name, pr.bio, pr.location, pr.created_at,
			        (SELECT count(*) FROM app.posts p WHERE p.author_id = pr.id AND p.parent_id IS NULL AND p.article_id IS NULL AND p.episode_id IS NULL),
			        COALESCE((SELECT extract(epoch FROM b.updated_at)::bigint FROM app.profile_banners b WHERE b.profile_id = pr.id), 0),
			        COALESCE(pr.instagram, ''), COALESCE(pr.linkedin, ''), COALESCE(pr.x, ''), COALESCE(pr.youtube, ''), COALESCE(pr.website, ''),
				        (SELECT count(*) FROM app.follows f WHERE f.followee_id = pr.id),
				        (SELECT count(*) FROM app.follows f WHERE f.follower_id = pr.id),
				        EXISTS (SELECT 1 FROM app.follows f WHERE f.follower_id = $2::uuid AND f.followee_id = pr.id)
			 FROM app.profiles pr WHERE pr.handle = $1",
        )
        .bind(handle)
        .bind(viewer)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let profile = PublicProfile {
            handle: row.try_get(0)?,
            avatar_url: row.try_get(1)?,
            display_name: row.try_get(2)?,
            bio: row.try_get(3)?,
            location: row.try_get(4)?,
            joined_at: row.try_get(5)?,
            posts: row.try_get(6)?,
            banner_version: row.try_get(7)?,
            instagram: row.try_get(8)?,
            linkedin: row.try_get(9)?,
            x: row.try_get(10)?,
            youtube: row.try_get(11)?,
            website: row.try_get(12)?,
            followers: row.try_get(13)?,
            following: row.try_get(14)?,
            is_following: row.try_get(15)?,
        };
        tx.commit().await?;
        Ok(Some(profile))
    }

    async fn read_banner(&self, handle: &str) -> Result<Option<Banner>, sqlx::Error> {
        let mut tx = self.viewer_tx(None).await?;
        let row = sqlx::query(
            "SELECT b.content_type, b.image, b.updated_at
			 FROM app.profile_banners b JOIN app.profiles pr ON pr.id = b.profile_id
			 WHERE pr.handle = $1",
        )
        .bind(handle)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let banner = Banner {
            content_type: row.try_get(0)?,
            image: row.try_get(1)?,
            updated_at: row.try_get(2)?,
        };
        tx.commit().await?;
        Ok(Some(banner))
    }

    async fn write_banner(&self, actor: Uuid, banner: Banner) -> Result<(), TxError> {
        let mut tx = self.user_tx(actor).await?;
        let result = sqlx::query(
            "INSERT INTO app.profile_banners (profile_id, content_type, image, updated_at)
			 SELECT id, $2, $3, now() FROM app.profiles WHERE id = $1
			 ON CONFLICT (profile_id) DO UPDATE
			 SET content_type = EXCLUDED.content_type, image = EXCLUDED.image, updated_at = now()",
        )
        .bind(actor)
        .bind(banner.content_type)
        .bind(banner.image)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() == 0 {
            return Err(ForumError::ProfileMissing.into());
        }
        tx.commit().await?;
        Ok(())
    }

    async fn read_members(
        &self,
        viewer: Option<Uuid>,
        listed_handle: Option<&str>,
        query: PostQuery<'_>,
    ) -> Result<Vec<Member>, TxError> {
        let mut tx = self.viewer_tx(viewer).await?;
        if let Some(handle) = listed_handle {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM app.profiles WHERE handle = $1)")
                    .bind(handle)
                    .fetch_one(&mut *tx)
                    .await?;
            if !exists {
                return Err(ForumError::NotFound.into());
            }
        }
        let members = query
            .fetch_all(&mut *tx)
            .await?
            .iter()
            .map(scan_member)
            .collect::<Result<Vec<_>, _>>()?;
        tx.commit().await?;
        Ok(members)
    }

    async fn change_follow(
        &self,
        actor: Uuid,
        handle: &str,
        follow_id: Option<Uuid>,
    ) -> Result<FollowState, TxError> {
        let mut tx = self.user_tx(actor).await?;
        let followee: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM app.profiles WHERE handle = $1")
                .bind(handle)
                .fetch_optional(&mut *tx)
                .await?;
        let followee = followee.ok_or(ForumError::NotFound)?;
        if followee == actor {
            return Err(ForumError::SelfFollow.into());
        }
        match follow_id {
            Some(follow_id) => {
                let has_profile: bool =
                    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM app.profiles WHERE id = $1)")
                        .bind(actor)
                        .fetch_one(&mut *tx)
                        .await?;
                if !has_profile {
                    return Err(ForumError::ProfileMissing.into());
                }
                sqlx::query(
                    "INSERT INTO app.follows (id, follower_id, followee_id) VALUES ($1, $2, $3)
					 ON CONFLICT (follower_id, followee_id) DO NOTHING",
                )
                .bind(follow_id)
                .bind(actor)
                .bind(followee)
                .execute(&mut *tx)
                .await?;
            }
            None => {
                sqlx::query("DELETE FROM app.follows WHERE follower_id = $1 AND followee_id = $2")
                    .bind(actor)
                    .bind(followee)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        let row = sqlx::query(
            "SELECT count(*), COALESCE(bool_or(follower_id = $2), false)
			 FROM app.follows WHERE followee_id = $1",
        )
        .bind(followee)
        .bind(actor)
        .fetch_one(&mut *tx)
        .await?;
        let state = FollowState {
            followers: row.try_get(0)?,
            following: row.try_get(1)?,
        };
        tx.commit().await?;
        Ok(state)
    }

    async fn read_notifications(
        &self,
        actor: Uuid,
        limit: i64,
    ) -> Result<Vec<Notification>, sqlx::Error> {
        let mut tx = self.user_tx(actor).await?;
        let notifications = sqlx::query(
            "SELECT p.id, pr.handle, pr.avatar_url, p.body, p.created_at,
			        COALESCE(p.created_at <= (SELECT n.read_at FROM app.notification_reads n WHERE n.account_id = $1), false)
			 FROM app.follows f
			 JOIN app.posts p ON p.author_id = f.followee_id AND p.created_at >= f.created_at
			 JOIN app.profiles pr ON pr.id = p.author_id
			 WHERE f.follower_id = $1
			   AND p.parent_id IS NULL AND p.article_id IS NULL AND p.episode_id IS NULL
			 ORDER BY p.created_at DESC, p.id DESC
			 LIMIT $2",
        )
        .bind(actor)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?
        .iter()
        .map(scan_notification)
        .collect::<Result<Vec<_>, _>>()?;
        tx.commit().await?;
        Ok(notifications)
    }

    async fn record_view(
        &self,
        viewer: Option<Uuid>,
        post_id: Uuid,
        viewer_key: &str,
    ) -> Result<(), TxError> {
        let mut tx = match viewer {
            Some(viewer) => self.user_tx(viewer).await?,
            None => self.pool.begin().await?,
        };
        sqlx::query(
            "INSERT INTO app.post_views (post_id, viewer_key) VALUES ($1, $2)
				 ON CONFLICT (post_id, viewer_key) DO NOTHING",
        )
        .bind(post_id)
        .bind(viewer_key)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

async fn insert_post(connection: &mut PgConnection, post: &PostRecord) -> Result<(), TxError> {
    let embed = post
        .embed
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| ForumError::Internal(anyhow::Error::new(error).context("encode embed")))?;
    sqlx::query(
        "INSERT INTO app.posts
			(id, author_id, parent_id, article_id, episode_id, category, city_label, sentiment, body, embed, created_at, updated_at)
		 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::jsonb, $11, $11)",
    )
    .bind(post.id)
    .bind(post.author_id)
    .bind(post.parent_id)
    .bind(post.article_id)
    .bind(post.episode_id.as_deref())
    .bind(post.category.as_str())
    .bind(post.city_label.as_str())
    .bind(post.sentiment.as_str())
    .bind(post.body.as_str())
    .bind(embed)
    .bind(post.created_at)
    .execute(connection)
    .await?;
    Ok(())
}

async fn insert_poll(connection: &mut PgConnection, poll: &PollRecord) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO app.polls (id, post_id, author_id, ends_at) VALUES ($1, $2, $3, $4)")
        .bind(poll.id)
        .bind(poll.post_id)
        .bind(poll.author_id)
        .bind(poll.ends_at)
        .execute(&mut *connection)
        .await?;
    for option in &poll.options {
        sqlx::query(
            "INSERT INTO app.poll_options (id, poll_id, author_id, position, label) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(option.id)
        .bind(poll.id)
        .bind(poll.author_id)
        .bind(option.position)
        .bind(option.label.as_str())
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

async fn require_author(
    connection: &mut PgConnection,
    actor: Uuid,
    post_id: Uuid,
) -> Result<(), TxError> {
    let author: Option<Uuid> = sqlx::query_scalar("SELECT author_id FROM app.posts WHERE id = $1")
        .bind(post_id)
        .fetch_optional(connection)
        .await?;
    match author {
        None => Err(ForumError::NotFound.into()),
        Some(author) if author != actor => Err(ForumError::Forbidden.into()),
        Some(_) => Ok(()),
    }
}

async fn require_open_poll(
    connection: &mut PgConnection,
    poll_id: Uuid,
    at: DateTime<Utc>,
) -> Result<(), TxError> {
    let ends_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT ends_at FROM app.polls WHERE id = $1")
            .bind(poll_id)
            .fetch_optional(connection)
            .await?;
    match ends_at {
        None => Err(ForumError::NotFound.into()),
        Some(ends_at) if at >= ends_at => Err(ForumError::PollClosed.into()),
        Some(_) => Ok(()),
    }
}

async fn query_posts(
    connection: &mut PgConnection,
    viewer: Option<Uuid>,
    query: PostQuery<'_>,
) -> Result<Vec<Post>, sqlx::Error> {
    let mut posts = query
        .fetch_all(&mut *connection)
        .await?
        .iter()
        .map(scan_post)
        .collect::<Result<Vec<_>, _>>()?;
    if posts.is_empty() {
        return Ok(posts);
    }
    let ids: Vec<Uuid> = posts.iter().map(|post| post.id).collect();
    let mut polls = query_polls(connection, viewer, ids).await?;
    for post in &mut posts {
        post.poll = polls.remove(&post.id);
    }
    Ok(posts)
}

fn scan_member(row: &PgRow) -> Result<Member, sqlx::Error> {
    Ok(Member {
        handle: row.try_get(0)?,
        avatar_url: row.try_get(1)?,
        display_name: row.try_get(2)?,
        bio: row.try_get(3)?,
        followers: row.try_get(4)?,
        following: row.try_get(5)?,
        is_following: row.try_get(6)?,
        role: row.try_get(7)?,
        market: row.try_get(8)?,
    })
}

fn scan_notification(row: &PgRow) -> Result<Notification, sqlx::Error> {
    Ok(Notification {
        post_id: row.try_get(0)?,
        actor_handle: row.try_get(1)?,
        actor_avatar_url: row.try_get(2)?,
        body: row.try_get(3)?,
        created_at: row.try_get(4)?,
        read: row.try_get(5)?,
    })
}

fn scan_post(row: &PgRow) -> Result<Post, sqlx::Error> {
    let episode_id: Option<String> = row.try_get(4)?;
    let embed: Option<Json<Embed>> = row.try_get(11)?;
    Ok(Post {
        id: row.try_get(0)?,
        author_id: row.try_get(1)?,
        parent_id: row.try_get(2)?,
        article_id: row.try_get(3)?,
        episode_id: episode_id.unwrap_or_default(),
        handle: row.try_get(5)?,
        avatar_url: row.try_get(6)?,
        category: row.try_get(7)?,
        city_label: row.try_get(8)?,
        sentiment: row.try_get(9)?,
        body: row.try_get(10)?,
        embed: embed.map(|Json(embed)| embed),
        created_at: row.try_get(12)?,
        updated_at: row.try_get(13)?,
        reactions: ReactionCounts {
            like: row.try_get(14)?,
            bull: row.try_get(15)?,
            bear: row.try_get(16)?,
        },
        my_reaction: row.try_get(17)?,
        replies: row.try_get(18)?,
        reposts: row.try_get(19)?,
        reposted: row.try_get(20)?,
        shares: row.try_get(21)?,
        views: row.try_get(22)?,
        following: row.try_get(23)?,
        poll: None,
    })
}

async fn query_polls(
    connection: &mut PgConnection,
    viewer: Option<Uuid>,
    post_ids: Vec<Uuid>,
) -> Result<HashMap<Uuid, Poll>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT pl.post_id, pl.id, pl.ends_at, o.id, o.label,
		        (SELECT count(*) FROM app.poll_votes v WHERE v.option_id = o.id),
		        (SELECT v.option_id FROM app.poll_votes v WHERE v.poll_id = pl.id AND v.account_id = $2::uuid)
		 FROM app.polls pl
		 JOIN app.poll_options o ON o.poll_id = pl.id
		 WHERE pl.post_id = ANY($1::uuid[])
		 ORDER BY pl.post_id, o.position",
    )
    .bind(post_ids)
    .bind(viewer)
    .fetch_all(connection)
    .await?;
    let mut polls = HashMap::new();
    for row in rows {
        let post_id: Uuid = row.try_get(0)?;
        let option = PollOption {
            id: row.try_get(3)?,
            label: row.try_get(4)?,
            votes: row.try_get(5)?,
        };
        let poll = Poll {
            id: row.try_get(1)?,
            ends_at: row.try_get(2)?,
            options: Vec::new(),
            my_vote: row.try_get(6)?,
        };
        polls.entry(post_id).or_insert(poll).options.push(option);
    }
    Ok(polls)
}

#[async_trait]
impl ForumStore for PostgresForumStore {
    async fn get_profile(&self, account_id: Uuid) -> Result<Profile, ForumError> {
        self.read_profile(account_id)
            .await
            .map_err(|error| TxError::Sql(error).wrap("get profile"))?
            .ok_or(ForumError::NotFound)
    }

    async fn get_public_profile(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
    ) -> Result<PublicProfile, ForumError> {
        self.read_public_profile(viewer, handle)
            .await
            .map_err(|error| TxError::Sql(error).wrap("get public profile"))?
            .ok_or(ForumError::NotFound)
    }

    async fn set_banner(&self, actor: Uuid, banner: Banner) -> Result<(), ForumError> {
        match self.write_banner(actor, banner).await {
            Ok(()) => Ok(()),
            Err(TxError::Domain(error @ ForumError::ProfileMissing)) => Err(error),
            Err(error) => Err(error.wrap("set banner")),
        }
    }

    async fn delete_banner(&self, actor: Uuid) -> Result<(), ForumError> {
        let query =
            sqlx::query("DELETE FROM app.profile_banners WHERE profile_id = $1").bind(actor);
        self.write(actor, query)
            .await
            .map_err(|error| error.wrap("delete banner"))
    }

    async fn get_banner(&self, handle: &str) -> Result<Banner, ForumError> {
        self.read_banner(handle)
            .await
            .map_err(|error| TxError::Sql(error).wrap("get banner"))?
            .ok_or(ForumError::NotFound)
    }

    async fn upsert_profile(&self, profile: &Profile) -> Result<(), ForumError> {
        let query = sqlx::query(
            "INSERT INTO app.profiles (id, handle, avatar_url, display_name, bio, location, instagram, linkedin, x, youtube, website)
			 VALUES ($1, $2, $3, $4, $5, $6, NULLIF($7, ''), NULLIF($8, ''), NULLIF($9, ''), NULLIF($10, ''), NULLIF($11, ''))
			 ON CONFLICT (id) DO UPDATE
			 SET handle = EXCLUDED.handle, avatar_url = EXCLUDED.avatar_url,
			     display_name = EXCLUDED.display_name, bio = EXCLUDED.bio, location = EXCLUDED.location,
			     instagram = EXCLUDED.instagram, linkedin = EXCLUDED.linkedin, x = EXCLUDED.x,
			     youtube = EXCLUDED.youtube, website = EXCLUDED.website,
			     updated_at = now()",
        )
        .bind(profile.account_id)
        .bind(profile.handle.as_str())
        .bind(profile.avatar_url.as_str())
        .bind(profile.display_name.as_str())
        .bind(profile.bio.as_str())
        .bind(profile.location.as_str())
        .bind(profile.instagram.as_str())
        .bind(profile.linkedin.as_str())
        .bind(profile.x.as_str())
        .bind(profile.youtube.as_str())
        .bind(profile.website.as_str());
        handle_write(
            "upsert profile",
            self.write(profile.account_id, query).await,
        )
    }

    async fn create_profile(&self, profile: &Profile) -> Result<(), ForumError> {
        let query = sqlx::query(
            "INSERT INTO app.profiles (id, handle, avatar_url) VALUES ($1, $2, $3)
			 ON CONFLICT (id) DO NOTHING",
        )
        .bind(profile.account_id)
        .bind(profile.handle.as_str())
        .bind(profile.avatar_url.as_str());
        handle_write(
            "create profile",
            self.write(profile.account_id, query).await,
        )
    }

    async fn create_posts(
        &self,
        actor: Uuid,
        posts: &[PostRecord],
        poll: Option<&PollRecord>,
    ) -> Result<(), ForumError> {
        match self.insert_all(actor, posts, poll).await {
            Ok(()) => Ok(()),
            Err(TxError::Domain(error @ ForumError::ProfileMissing)) => Err(error),
            Err(error)
                if error.has_code(FOREIGN_KEY_VIOLATION) || error.has_code(RLS_VIOLATION) =>
            {
                Err(ForumError::NotFound)
            }
            Err(error) => Err(error.wrap("create posts")),
        }
    }

    async fn get_post(&self, viewer: Option<Uuid>, post_id: Uuid) -> Result<Post, ForumError> {
        let query = sqlx::query(concat!(post_columns!(), " WHERE p.id = $2"))
            .bind(viewer)
            .bind(post_id);
        self.list("get post", viewer, query)
            .await?
            .into_iter()
            .next()
            .ok_or(ForumError::NotFound)
    }

    async fn list_feed(
        &self,
        viewer: Option<Uuid>,
        query: FeedQuery,
    ) -> Result<Vec<Post>, ForumError> {
        let statement = sqlx::query(concat!(
            post_columns!(),
            "
			 WHERE (CASE $5
			          WHEN 'replies' THEN p.parent_id IS NOT NULL
			          WHEN 'articles' THEN p.parent_id IS NULL AND p.article_id IS NOT NULL
			          ELSE p.parent_id IS NULL AND p.article_id IS NULL AND p.episode_id IS NULL
			        END)
			   AND ($2 = '' OR p.category = $2)
			   AND ($4 = '' OR pr.handle = $4)
			   AND (NOT $6 OR p.author_id IN (SELECT f.followee_id FROM app.follows f WHERE f.follower_id = $1::uuid))
			 ORDER BY p.created_at DESC, p.id DESC
			 LIMIT $3"
        ))
        .bind(viewer)
        .bind(query.category)
        .bind(query.limit)
        .bind(query.author)
        .bind(query.tab.as_str())
        .bind(query.followed_only);
        self.list("list feed", viewer, statement).await
    }

    async fn list_replies(
        &self,
        viewer: Option<Uuid>,
        parent_id: Uuid,
        limit: i64,
    ) -> Result<Vec<Post>, ForumError> {
        let query = sqlx::query(concat!(
            post_columns!(),
            "
			 WHERE p.parent_id = $2
			 ORDER BY p.created_at, p.id
			 LIMIT $3"
        ))
        .bind(viewer)
        .bind(parent_id)
        .bind(limit);
        self.list("list replies", viewer, query).await
    }

    async fn list_answered_threads(&self, limit: i64) -> Result<Vec<SitemapThread>, ForumError> {
        let read = async {
            let mut tx = self.viewer_tx(None).await?;
            let rows = sqlx::query(
                "SELECT p.id, GREATEST(p.updated_at, max(c.updated_at)) AS updated_at
				 FROM app.posts p
				 JOIN app.posts c ON c.parent_id = p.id
				 WHERE p.parent_id IS NULL AND p.article_id IS NULL AND p.episode_id IS NULL
				 GROUP BY p.id
				 ORDER BY p.created_at DESC, p.id DESC
				 LIMIT $1",
            )
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
            tx.commit().await?;
            rows.iter()
                .map(|row| {
                    Ok(SitemapThread {
                        id: row.try_get("id")?,
                        updated_at: row.try_get("updated_at")?,
                    })
                })
                .collect::<Result<_, sqlx::Error>>()
        };
        read.await
            .map_err(|error| TxError::Sql(error).wrap("list threads for the sitemap"))
    }

    async fn list_article_posts(
        &self,
        viewer: Option<Uuid>,
        query: ArticlePostsQuery,
    ) -> Result<Vec<Post>, ForumError> {
        let sql = match query.sort {
            ArticleSort::Top => top_level_page!("article_id", top_order),
            ArticleSort::Latest => top_level_page!("article_id", latest_order),
        };
        let statement = sqlx::query(sql)
            .bind(viewer)
            .bind(query.article_id)
            .bind(query.limit)
            .bind(query.offset);
        self.list("list article posts", viewer, statement).await
    }

    async fn list_episode_posts(
        &self,
        viewer: Option<Uuid>,
        query: EpisodePostsQuery,
    ) -> Result<Vec<Post>, ForumError> {
        let sql = match query.sort {
            ArticleSort::Top => top_level_page!("episode_id", top_order),
            ArticleSort::Latest => top_level_page!("episode_id", latest_order),
        };
        let statement = sqlx::query(sql)
            .bind(viewer)
            .bind(query.episode_id)
            .bind(query.limit)
            .bind(query.offset);
        self.list("list episode posts", viewer, statement).await
    }

    async fn update_post(
        &self,
        actor: Uuid,
        post_id: Uuid,
        edit: PostEdit,
        at: DateTime<Utc>,
    ) -> Result<(), ForumError> {
        let query = sqlx::query(
            "UPDATE app.posts SET body = $3, sentiment = $4, updated_at = $5
			 WHERE id = $1 AND author_id = $2",
        )
        .bind(post_id)
        .bind(actor)
        .bind(edit.body)
        .bind(edit.sentiment)
        .bind(at);
        owned_write(
            "update post",
            self.owned_post_write(actor, post_id, query).await,
        )
    }

    async fn delete_post(&self, actor: Uuid, post_id: Uuid) -> Result<(), ForumError> {
        let query = sqlx::query("DELETE FROM app.posts WHERE id = $1 AND author_id = $2")
            .bind(post_id)
            .bind(actor);
        owned_write(
            "delete post",
            self.owned_post_write(actor, post_id, query).await,
        )
    }

    async fn set_reaction(
        &self,
        actor: Uuid,
        reaction_id: Uuid,
        post_id: Uuid,
        kind: &str,
    ) -> Result<(), ForumError> {
        let query = sqlx::query(
            "INSERT INTO app.reactions (id, post_id, account_id, kind) VALUES ($1, $2, $3, $4)
			 ON CONFLICT (post_id, account_id) DO UPDATE SET kind = EXCLUDED.kind",
        )
        .bind(reaction_id)
        .bind(post_id)
        .bind(actor)
        .bind(kind);
        owned_write("set reaction", self.write(actor, query).await)
    }

    async fn delete_reaction(&self, actor: Uuid, post_id: Uuid) -> Result<(), ForumError> {
        let query = sqlx::query("DELETE FROM app.reactions WHERE post_id = $1 AND account_id = $2")
            .bind(post_id)
            .bind(actor);
        owned_write("delete reaction", self.write(actor, query).await)
    }

    async fn add_repost(
        &self,
        actor: Uuid,
        repost_id: Uuid,
        post_id: Uuid,
    ) -> Result<(), ForumError> {
        let query = sqlx::query(
            "INSERT INTO app.reposts (id, post_id, account_id) VALUES ($1, $2, $3)
			 ON CONFLICT (post_id, account_id) DO NOTHING",
        )
        .bind(repost_id)
        .bind(post_id)
        .bind(actor);
        owned_write("add repost", self.write(actor, query).await)
    }

    async fn delete_repost(&self, actor: Uuid, post_id: Uuid) -> Result<(), ForumError> {
        let query = sqlx::query("DELETE FROM app.reposts WHERE post_id = $1 AND account_id = $2")
            .bind(post_id)
            .bind(actor);
        owned_write("delete repost", self.write(actor, query).await)
    }

    async fn add_share(
        &self,
        actor: Uuid,
        share_id: Uuid,
        post_id: Uuid,
    ) -> Result<(), ForumError> {
        let query = sqlx::query(
            "INSERT INTO app.shares (id, post_id, account_id) VALUES ($1, $2, $3)
			 ON CONFLICT (post_id, account_id) DO NOTHING",
        )
        .bind(share_id)
        .bind(post_id)
        .bind(actor);
        owned_write("add share", self.write(actor, query).await)
    }

    async fn add_view(
        &self,
        viewer: Option<Uuid>,
        post_id: Uuid,
        viewer_key: &str,
    ) -> Result<(), ForumError> {
        owned_write(
            "add view",
            self.record_view(viewer, post_id, viewer_key).await,
        )
    }

    async fn set_vote(
        &self,
        actor: Uuid,
        vote_id: Uuid,
        poll_id: Uuid,
        option_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<(), ForumError> {
        owned_write(
            "set vote",
            self.upsert_vote(actor, vote_id, poll_id, option_id, at)
                .await,
        )
    }

    async fn delete_vote(
        &self,
        actor: Uuid,
        poll_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<(), ForumError> {
        owned_write("delete vote", self.remove_vote(actor, poll_id, at).await)
    }

    async fn list_people(
        &self,
        viewer: Option<Uuid>,
        query: PeopleQuery,
    ) -> Result<Vec<Member>, ForumError> {
        let statement = sqlx::query(concat!(
            member_columns!(),
            "
			 FROM app.profiles pr
			 LEFT JOIN app.pros pro ON pro.id = pr.id
			 WHERE ($2::text = ''
			        OR strpos(lower(pr.handle), lower($2::text)) > 0
			        OR strpos(lower(pr.display_name), lower($2::text)) > 0)
			   AND ($5::text = '' OR pro.role = $5::text)
			   AND ($6::text = '' OR pro.market = $6::text)
			 ORDER BY (strpos(lower(pr.handle), lower($2::text)) = 1
			           OR strpos(lower(pr.display_name), lower($2::text)) = 1) DESC,
			          5 DESC, pr.handle
			 LIMIT $3 OFFSET $4"
        ))
        .bind(viewer)
        .bind(query.text)
        .bind(query.limit)
        .bind(query.offset)
        .bind(query.role)
        .bind(query.market);
        member_list_read(
            "list people",
            self.read_members(viewer, None, statement).await,
        )
    }

    async fn list_notifications(
        &self,
        actor: Uuid,
        limit: i64,
    ) -> Result<Vec<Notification>, ForumError> {
        self.read_notifications(actor, limit)
            .await
            .map_err(|error| TxError::Sql(error).wrap("list notifications"))
    }

    async fn mark_notifications_read(
        &self,
        actor: Uuid,
        at: DateTime<Utc>,
    ) -> Result<(), ForumError> {
        let query = sqlx::query(
            "INSERT INTO app.notification_reads (account_id, read_at) VALUES ($1, $2)
			 ON CONFLICT (account_id) DO UPDATE SET read_at = EXCLUDED.read_at",
        )
        .bind(actor)
        .bind(at);
        self.write(actor, query)
            .await
            .map_err(|error| error.wrap("mark notifications read"))
    }

    async fn add_follow(
        &self,
        actor: Uuid,
        follow_id: Uuid,
        handle: &str,
    ) -> Result<FollowState, ForumError> {
        follow_write(
            "add follow",
            self.change_follow(actor, handle, Some(follow_id)).await,
        )
    }

    async fn delete_follow(&self, actor: Uuid, handle: &str) -> Result<FollowState, ForumError> {
        follow_write(
            "delete follow",
            self.change_follow(actor, handle, None).await,
        )
    }

    async fn list_followers(
        &self,
        viewer: Option<Uuid>,
        query: FollowListQuery,
    ) -> Result<Vec<Member>, ForumError> {
        let statement = sqlx::query(follow_list!("follower_id", "followee_id"))
            .bind(viewer)
            .bind(query.handle.as_str())
            .bind(query.limit)
            .bind(query.offset);
        member_list_read(
            "list followers",
            self.read_members(viewer, Some(&query.handle), statement)
                .await,
        )
    }

    async fn list_following(
        &self,
        viewer: Option<Uuid>,
        query: FollowListQuery,
    ) -> Result<Vec<Member>, ForumError> {
        let statement = sqlx::query(follow_list!("followee_id", "follower_id"))
            .bind(viewer)
            .bind(query.handle.as_str())
            .bind(query.limit)
            .bind(query.offset);
        member_list_read(
            "list following",
            self.read_members(viewer, Some(&query.handle), statement)
                .await,
        )
    }
}
