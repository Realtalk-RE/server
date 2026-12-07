use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use tokio::sync::Mutex;

use super::ports::{ChannelVideoStore, StatusReporter, VideoSource};
use crate::domain::{
    ChannelUploads, LiveError, MAX_VIDEOS, Status, Video, VideoItem, finished, live_status,
    merge_videos, newest_first, to_video_item, too_short_for_long_form,
};

const STATUS_TTL: TimeDelta = TimeDelta::minutes(1);

type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[derive(Default)]
struct Cache {
    status: Status,
    videos: Vec<Video>,
    checked_at: Option<DateTime<Utc>>,
}

pub struct LiveService {
    source: Arc<dyn VideoSource>,
    store: Arc<dyn ChannelVideoStore>,
    now: Clock,
    cache: Mutex<Cache>,
}

impl LiveService {
    pub fn new(source: Arc<dyn VideoSource>, store: Arc<dyn ChannelVideoStore>) -> Self {
        Self {
            source,
            store,
            now: Arc::new(Utc::now),
            cache: Mutex::new(Cache::default()),
        }
    }

    pub fn with_clock(mut self, now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.now = Arc::new(now);
        self
    }

    pub async fn status(&self) -> Status {
        let mut cache = self.cache.lock().await;
        self.refresh(&mut cache).await;
        cache.status.clone()
    }

    pub async fn videos(&self, limit: i64) -> Vec<VideoItem> {
        let mut cache = self.cache.lock().await;
        self.refresh(&mut cache).await;
        let limit = usize::try_from(limit)
            .ok()
            .filter(|limit| (1..=MAX_VIDEOS).contains(limit))
            .unwrap_or(MAX_VIDEOS);
        cache
            .videos
            .iter()
            .filter(|video| finished(video) && !video.short && !too_short_for_long_form(video))
            .take(limit)
            .map(to_video_item)
            .collect()
    }

    async fn refresh(&self, cache: &mut Cache) {
        let now = (self.now)();
        if cache
            .checked_at
            .is_some_and(|checked| now.signed_duration_since(checked) < STATUS_TTL)
        {
            return;
        }
        cache.checked_at = Some(now);

        let uploads = match self.source.recent_uploads().await {
            Ok(uploads) => uploads,
            Err(error) => {
                tracing::error!(error = %error, "Check YouTube live status");
                return;
            }
        };
        if uploads.playlist_id.is_empty() {
            cache.status = Status::default();
            cache.videos = Vec::new();
            return;
        }
        let fetched = match self.fetch_unstored(&uploads).await {
            Ok(fetched) => fetched,
            Err(error) => {
                tracing::error!(error = %error, "Check YouTube live status");
                return;
            }
        };
        cache.status = live_status(&fetched);
        let done: Vec<Video> = fetched.into_iter().filter(finished).collect();
        if let Err(error) = self
            .store
            .save_channel_videos(&uploads.playlist_id, &done, now)
            .await
        {
            tracing::error!(error = %error, "Save channel videos");
        }
        let stored = match self
            .store
            .channel_videos(&uploads.playlist_id, MAX_VIDEOS)
            .await
        {
            Ok(stored) => stored,
            Err(error) => {
                tracing::error!(error = %error, "Read channel videos");
                merge_videos(&done, &cache.videos)
            }
        };
        cache.videos = newest_first(stored);
    }

    async fn fetch_unstored(&self, uploads: &ChannelUploads) -> Result<Vec<Video>, LiveError> {
        let ids: Vec<String> = uploads
            .videos
            .iter()
            .map(|video| video.id.clone())
            .collect();
        let shorts: HashMap<&str, bool> = uploads
            .videos
            .iter()
            .map(|video| (video.id.as_str(), video.short))
            .collect();
        let stored = match self
            .store
            .stored_channel_video_ids(&uploads.playlist_id, &ids)
            .await
        {
            Ok(stored) => stored,
            Err(error) => {
                tracing::error!(error = %error, "Read stored channel videos");
                HashSet::new()
            }
        };
        let pending: Vec<String> = ids.into_iter().filter(|id| !stored.contains(id)).collect();
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let mut videos = self.source.videos(&pending).await?;
        for video in &mut videos {
            video.short = shorts.get(video.id.as_str()).copied().unwrap_or(false);
        }
        Ok(videos)
    }
}

#[async_trait]
impl StatusReporter for LiveService {
    async fn status(&self) -> Status {
        LiveService::status(self).await
    }

    async fn videos(&self, limit: i64) -> Vec<VideoItem> {
        LiveService::videos(self, limit).await
    }
}

#[cfg(test)]
#[path = "service_test.rs"]
mod tests;
