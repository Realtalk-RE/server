use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

use crate::application::ChannelVideoStore;
use crate::domain::{BroadcastState, LiveError, MIN_LONG_FORM_DURATION, Video};

const MAX_STORED_TITLE_CHARS: usize = 500;

pub struct PostgresLiveStore {
    pool: PgPool,
}

impl PostgresLiveStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const UPSERT_CHANNEL_VIDEO_SQL: &str = "
	INSERT INTO app.youtube_videos (video_id, title, channel_title, published_at, duration_seconds,
		broadcast_state, started_at, ended_at, is_short, thumbnail_url, large_thumbnail_url, fetched_at)
	VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
	ON CONFLICT (video_id) DO UPDATE SET
		title = EXCLUDED.title,
		channel_title = EXCLUDED.channel_title,
		published_at = EXCLUDED.published_at,
		duration_seconds = EXCLUDED.duration_seconds,
		broadcast_state = EXCLUDED.broadcast_state,
		started_at = EXCLUDED.started_at,
		ended_at = EXCLUDED.ended_at,
		is_short = app.youtube_videos.is_short OR EXCLUDED.is_short,
		thumbnail_url = EXCLUDED.thumbnail_url,
		large_thumbnail_url = EXCLUDED.large_thumbnail_url,
		fetched_at = EXCLUDED.fetched_at";

const INSERT_CHANNEL_MEMBERSHIP_SQL: &str = "
	INSERT INTO app.youtube_playlist_videos (playlist_id, video_id) VALUES ($1, $2)
	ON CONFLICT (playlist_id, video_id) DO NOTHING";

impl PostgresLiveStore {
    async fn save(
        &self,
        playlist_id: &str,
        videos: &[(&Video, &'static str)],
        fetched_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        for (video, state) in videos {
            let seconds = i32::try_from(video.duration.as_secs())
                .map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
            sqlx::query(UPSERT_CHANNEL_VIDEO_SQL)
                .bind(&video.id)
                .bind(truncate_chars(&video.title, MAX_STORED_TITLE_CHARS))
                .bind(truncate_chars(&video.channel, MAX_STORED_TITLE_CHARS))
                .bind(video.published_at)
                .bind(seconds)
                .bind(*state)
                .bind(video.started_at)
                .bind(video.ended_at)
                .bind(video.short)
                .bind(&video.thumbnail_url)
                .bind(&video.large_thumbnail_url)
                .bind(fetched_at)
                .execute(&mut *tx)
                .await?;
            sqlx::query(INSERT_CHANNEL_MEMBERSHIP_SQL)
                .bind(playlist_id)
                .bind(&video.id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await
    }

    async fn read(&self, playlist_id: &str, limit: usize) -> Result<Vec<Video>, sqlx::Error> {
        let rows = sqlx::query(
            "
		SELECT v.video_id, v.title, v.channel_title, v.broadcast_state, v.started_at, v.ended_at,
			v.thumbnail_url, v.large_thumbnail_url, v.published_at, v.duration_seconds, v.is_short
		FROM app.youtube_playlist_videos p
		JOIN app.youtube_videos v ON v.video_id = p.video_id
		WHERE p.playlist_id = $1
		  AND NOT v.is_short
		  AND (v.duration_seconds = 0 OR v.duration_seconds >= $3)
		  AND (v.broadcast_state = 'none' OR (v.broadcast_state = 'live' AND v.ended_at IS NOT NULL))
		ORDER BY v.published_at DESC NULLS LAST, v.video_id
		LIMIT $2",
        )
        .bind(playlist_id)
        .bind(limit as i64)
        .bind(MIN_LONG_FORM_DURATION.as_secs() as i32)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                let seconds: i32 = row.try_get("duration_seconds")?;
                Ok(Video {
                    id: row.try_get("video_id")?,
                    title: row.try_get("title")?,
                    channel: row.try_get("channel_title")?,
                    state: BroadcastState::parse(row.try_get("broadcast_state")?),
                    started_at: row.try_get("started_at")?,
                    ended_at: row.try_get("ended_at")?,
                    viewers: 0,
                    thumbnail_url: row.try_get("thumbnail_url")?,
                    large_thumbnail_url: row.try_get("large_thumbnail_url")?,
                    published_at: row.try_get("published_at")?,
                    duration: Duration::from_secs(u64::try_from(seconds).unwrap_or(0)),
                    short: row.try_get("is_short")?,
                })
            })
            .collect()
    }
}

#[async_trait]
impl ChannelVideoStore for PostgresLiveStore {
    async fn stored_channel_video_ids(
        &self,
        playlist_id: &str,
        ids: &[String],
    ) -> Result<HashSet<String>, LiveError> {
        if ids.is_empty() {
            return Ok(HashSet::new());
        }
        let found: Vec<String> = sqlx::query_scalar(
            "
		SELECT video_id FROM app.youtube_playlist_videos
		WHERE playlist_id = $1 AND video_id = ANY($2)",
        )
        .bind(playlist_id)
        .bind(ids)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| database_error(error).context("read stored channel videos"))?;
        Ok(found.into_iter().collect())
    }

    async fn save_channel_videos(
        &self,
        playlist_id: &str,
        videos: &[Video],
        fetched_at: DateTime<Utc>,
    ) -> Result<(), LiveError> {
        let storable: Vec<(&Video, &'static str)> = videos
            .iter()
            .filter(|video| !video.id.is_empty())
            .filter_map(|video| Some((video, video.state.storable()?)))
            .collect();
        if storable.is_empty() {
            return Ok(());
        }
        self.save(playlist_id, &storable, fetched_at)
            .await
            .map_err(|error| database_error(error).context("save channel videos"))
    }

    async fn channel_videos(
        &self,
        playlist_id: &str,
        limit: usize,
    ) -> Result<Vec<Video>, LiveError> {
        self.read(playlist_id, limit)
            .await
            .map_err(|error| database_error(error).context("read channel videos"))
    }
}

fn truncate_chars(value: &str, limit: usize) -> &str {
    value
        .char_indices()
        .nth(limit)
        .map_or(value, |(end, _)| &value[..end])
}

fn database_error(error: sqlx::Error) -> LiveError {
    LiveError::Database(Box::new(error))
}
