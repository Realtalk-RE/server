use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

use crate::application::PlaylistStore;
use crate::domain::{BroadcastState, PodcastError, YouTubeVideo};

const UPSERT_PLAYLIST_VIDEO_SQL: &str = "
	INSERT INTO app.youtube_videos (video_id, title, description, channel_title, published_at,
		duration_seconds, broadcast_state, thumbnail_url, large_thumbnail_url, fetched_at)
	VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
	ON CONFLICT (video_id) DO UPDATE SET
		title = EXCLUDED.title,
		description = EXCLUDED.description,
		channel_title = EXCLUDED.channel_title,
		published_at = EXCLUDED.published_at,
		duration_seconds = EXCLUDED.duration_seconds,
		broadcast_state = EXCLUDED.broadcast_state,
		thumbnail_url = EXCLUDED.thumbnail_url,
		large_thumbnail_url = EXCLUDED.large_thumbnail_url,
		fetched_at = EXCLUDED.fetched_at";

pub struct PostgresPodcastStore {
    pool: PgPool,
}

impl PostgresPodcastStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn save(
        &self,
        videos: &[YouTubeVideo],
        fetched_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        for video in videos {
            let seconds = i32::try_from(video.duration.as_secs())
                .map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
            sqlx::query(UPSERT_PLAYLIST_VIDEO_SQL)
                .bind(&video.id)
                .bind(&video.title)
                .bind(&video.description)
                .bind(&video.channel_title)
                .bind(video.published_at)
                .bind(seconds)
                .bind(video.state.as_str())
                .bind(&video.thumbnail_url)
                .bind(&video.large_thumbnail_url)
                .bind(fetched_at)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await
    }

    async fn replace(
        &self,
        playlist_id: &str,
        video_ids: &[String],
        synced_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let video_ids = (!video_ids.is_empty()).then_some(video_ids);
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "DELETE FROM app.youtube_playlist_videos WHERE playlist_id = $1 AND NOT (video_id = ANY($2))",
        )
        .bind(playlist_id)
        .bind(video_ids)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "
			INSERT INTO app.youtube_playlist_videos (playlist_id, video_id)
			SELECT $1, video_id FROM app.youtube_videos WHERE video_id = ANY($2)
			ON CONFLICT (playlist_id, video_id) DO NOTHING",
        )
        .bind(playlist_id)
        .bind(video_ids)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "
			INSERT INTO app.youtube_playlist_syncs (playlist_id, synced_at) VALUES ($1, $2)
			ON CONFLICT (playlist_id) DO UPDATE SET synced_at = EXCLUDED.synced_at",
        )
        .bind(playlist_id)
        .bind(synced_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    async fn read(
        &self,
        playlist_id: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeVideo>, sqlx::Error> {
        let rows = sqlx::query(
            "
		SELECT v.video_id, v.title, v.description, v.channel_title, v.published_at, v.duration_seconds,
			v.broadcast_state, v.thumbnail_url, v.large_thumbnail_url
		FROM app.youtube_playlist_videos p
		JOIN app.youtube_videos v ON v.video_id = p.video_id
		WHERE p.playlist_id = $1
		ORDER BY v.published_at DESC NULLS LAST, v.video_id
		LIMIT $2",
        )
        .bind(playlist_id)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                let seconds: i32 = row.try_get("duration_seconds")?;
                let state: &str = row.try_get("broadcast_state")?;
                Ok(YouTubeVideo {
                    id: row.try_get("video_id")?,
                    title: row.try_get("title")?,
                    description: row.try_get("description")?,
                    channel_title: row.try_get("channel_title")?,
                    published_at: row.try_get("published_at")?,
                    duration: Duration::from_secs(u64::try_from(seconds).unwrap_or(0)),
                    state: BroadcastState::parse(state).ok_or_else(|| {
                        sqlx::Error::Decode(format!("unknown broadcast state {state:?}").into())
                    })?,
                    thumbnail_url: row.try_get("thumbnail_url")?,
                    large_thumbnail_url: row.try_get("large_thumbnail_url")?,
                })
            })
            .collect()
    }
}

fn database_error(error: sqlx::Error) -> PodcastError {
    PodcastError::Database(Box::new(error))
}

#[async_trait]
impl PlaylistStore for PostgresPodcastStore {
    async fn playlist_synced_at(
        &self,
        playlist_id: &str,
    ) -> Result<Option<DateTime<Utc>>, PodcastError> {
        sqlx::query_scalar(
            "SELECT synced_at FROM app.youtube_playlist_syncs WHERE playlist_id = $1",
        )
        .bind(playlist_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| database_error(error).context("read playlist sync time"))
    }

    async fn settled_video_ids(&self, ids: &[String]) -> Result<HashSet<String>, PodcastError> {
        if ids.is_empty() {
            return Ok(HashSet::new());
        }
        let found: Vec<String> = sqlx::query_scalar(
            "SELECT video_id FROM app.youtube_videos WHERE video_id = ANY($1) AND broadcast_state = 'none'",
        )
        .bind(ids)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| database_error(error).context("read stored videos"))?;
        Ok(found.into_iter().collect())
    }

    async fn save_videos(
        &self,
        videos: &[YouTubeVideo],
        fetched_at: DateTime<Utc>,
    ) -> Result<(), PodcastError> {
        if videos.is_empty() {
            return Ok(());
        }
        self.save(videos, fetched_at)
            .await
            .map_err(|error| database_error(error).context("save videos"))
    }

    async fn replace_playlist(
        &self,
        playlist_id: &str,
        video_ids: &[String],
        synced_at: DateTime<Utc>,
    ) -> Result<(), PodcastError> {
        self.replace(playlist_id, video_ids, synced_at)
            .await
            .map_err(|error| database_error(error).context(format!("save playlist {playlist_id}")))
    }

    async fn playlist_videos(
        &self,
        playlist_id: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeVideo>, PodcastError> {
        self.read(playlist_id, limit)
            .await
            .map_err(|error| database_error(error).context(format!("read playlist {playlist_id}")))
    }
}
