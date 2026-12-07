use std::collections::HashSet;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::domain::{ChannelUploads, LiveError, Status, Video, VideoItem};

#[async_trait]
pub trait VideoSource: Send + Sync {
    async fn recent_uploads(&self) -> Result<ChannelUploads, LiveError>;
    async fn videos(&self, ids: &[String]) -> Result<Vec<Video>, LiveError>;
}

#[async_trait]
pub trait ChannelVideoStore: Send + Sync {
    async fn stored_channel_video_ids(
        &self,
        playlist_id: &str,
        ids: &[String],
    ) -> Result<HashSet<String>, LiveError>;
    async fn save_channel_videos(
        &self,
        playlist_id: &str,
        videos: &[Video],
        fetched_at: DateTime<Utc>,
    ) -> Result<(), LiveError>;
    async fn channel_videos(
        &self,
        playlist_id: &str,
        limit: usize,
    ) -> Result<Vec<Video>, LiveError>;
}

#[async_trait]
pub trait StatusReporter: Send + Sync {
    async fn status(&self) -> Status;
    async fn videos(&self, limit: i64) -> Vec<VideoItem>;
}
