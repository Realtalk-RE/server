use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::domain::{Episode, PodcastError, Show, YouTubeVideo};

#[async_trait]
pub trait FeedReader: Send + Sync {
    async fn episodes(&self, show: &Show) -> Result<Vec<Episode>, PodcastError>;
}

#[async_trait]
pub trait PlaylistSource: Send + Sync {
    async fn playlist_video_ids(&self, playlist_id: &str) -> Result<Vec<String>, PodcastError>;
    async fn videos(&self, ids: &[String]) -> Result<Vec<YouTubeVideo>, PodcastError>;
}

#[async_trait]
pub trait PlaylistStore: Send + Sync {
    async fn playlist_synced_at(
        &self,
        playlist_id: &str,
    ) -> Result<Option<DateTime<Utc>>, PodcastError>;
    async fn settled_video_ids(&self, ids: &[String]) -> Result<HashSet<String>, PodcastError>;
    async fn save_videos(
        &self,
        videos: &[YouTubeVideo],
        fetched_at: DateTime<Utc>,
    ) -> Result<(), PodcastError>;
    async fn replace_playlist(
        &self,
        playlist_id: &str,
        video_ids: &[String],
        synced_at: DateTime<Utc>,
    ) -> Result<(), PodcastError>;
    async fn playlist_videos(
        &self,
        playlist_id: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeVideo>, PodcastError>;
}

#[async_trait]
pub trait UseCases: Send + Sync {
    async fn shows(&self) -> (Vec<Show>, HashMap<String, Episode>);
    async fn episodes(&self, show_id: &str, limit: i64) -> Option<(Show, Vec<Episode>)>;
}
