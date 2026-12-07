use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::sync::Mutex;

use super::ports::{FeedReader, PlaylistSource, PlaylistStore, UseCases};
use crate::domain::{
    Episode, FEED_TTL, MAX_EPISODES, PodcastError, RETRY_AFTER, Show, YOUTUBE_PAGE_SIZE,
    newest_first, playlist_episodes,
};

type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[derive(Clone, Default)]
struct CachedFeed {
    episodes: Vec<Episode>,
    fetched_at: Option<DateTime<Utc>>,
    failed_at: Option<DateTime<Utc>>,
}

pub struct Service {
    shows: Vec<Show>,
    rss: Arc<dyn FeedReader>,
    youtube: Arc<dyn PlaylistSource>,
    playlist: Arc<dyn PlaylistStore>,
    now: Clock,
    feeds: Mutex<HashMap<String, CachedFeed>>,
}

impl Service {
    pub fn new(
        shows: Vec<Show>,
        rss: Arc<dyn FeedReader>,
        youtube: Arc<dyn PlaylistSource>,
        playlist: Arc<dyn PlaylistStore>,
    ) -> Self {
        Self {
            shows,
            rss,
            youtube,
            playlist,
            now: Arc::new(Utc::now),
            feeds: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_clock(mut self, now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.now = Arc::new(now);
        self
    }

    pub async fn shows(&self) -> (Vec<Show>, HashMap<String, Episode>) {
        let mut latest = HashMap::new();
        for show in &self.shows {
            if let Some(episode) = self.cached_episodes(show).await.into_iter().next() {
                latest.insert(show.id.clone(), episode);
            }
        }
        (self.shows.clone(), latest)
    }

    pub async fn latest(&self) -> Option<Episode> {
        let (shows, mut latest) = self.shows().await;
        shows
            .iter()
            .filter_map(|show| latest.remove(&show.id))
            .reduce(|newest, episode| {
                if episode.published_at > newest.published_at {
                    episode
                } else {
                    newest
                }
            })
    }

    pub async fn episodes(&self, show_id: &str, limit: i64) -> Option<(Show, Vec<Episode>)> {
        let show = self.shows.iter().find(|show| show.id == show_id)?;
        let limit = usize::try_from(limit)
            .ok()
            .filter(|limit| (1..=MAX_EPISODES).contains(limit))
            .unwrap_or(MAX_EPISODES);
        let mut episodes = self.cached_episodes(show).await;
        episodes.truncate(limit);
        Some((show.clone(), episodes))
    }

    async fn cached_episodes(&self, show: &Show) -> Vec<Episode> {
        if show.feed_url.is_empty() && show.playlist_id.is_empty() {
            return Vec::new();
        }
        let mut feeds = self.feeds.lock().await;
        let now = (self.now)();
        let mut entry = feeds.get(&show.id).cloned().unwrap_or_default();
        let fresh = entry
            .fetched_at
            .is_some_and(|at| now.signed_duration_since(at) < FEED_TTL);
        let backing_off = entry
            .failed_at
            .is_some_and(|at| now.signed_duration_since(at) < RETRY_AFTER);
        if fresh || backing_off {
            return entry.episodes;
        }
        let (mut episodes, error) = self.read(show, now).await;
        newest_first(&mut episodes);
        match error {
            Some(error) => {
                tracing::error!(show = %show.id, error = %error, "Read podcast feed");
                entry.failed_at = Some(now);
                if !episodes.is_empty() {
                    entry.episodes = episodes;
                }
            }
            None => {
                entry = CachedFeed {
                    episodes,
                    fetched_at: Some(now),
                    failed_at: None,
                };
            }
        }
        let current = entry.episodes.clone();
        feeds.insert(show.id.clone(), entry);
        current
    }

    async fn read(&self, show: &Show, now: DateTime<Utc>) -> (Vec<Episode>, Option<PodcastError>) {
        if show.playlist_id.is_empty() {
            return match self.rss.episodes(show).await {
                Ok(episodes) => (episodes, None),
                Err(error) => (Vec::new(), Some(error)),
            };
        }
        self.read_playlist(show, now).await
    }

    async fn read_playlist(
        &self,
        show: &Show,
        now: DateTime<Utc>,
    ) -> (Vec<Episode>, Option<PodcastError>) {
        let sync_error = match self.sync_playlist_if_stale(&show.playlist_id, now).await {
            Ok(()) | Err(PodcastError::YouTubeDisabled) => None,
            Err(error) => Some(error),
        };
        match self
            .playlist
            .playlist_videos(&show.playlist_id, MAX_EPISODES)
            .await
        {
            Ok(videos) => (playlist_episodes(&show.id, videos), sync_error),
            Err(error) => {
                let error = match sync_error {
                    Some(sync) => PodcastError::Joined(Box::new(sync), Box::new(error)),
                    None => error,
                };
                (Vec::new(), Some(error))
            }
        }
    }

    async fn sync_playlist_if_stale(
        &self,
        playlist_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), PodcastError> {
        let synced_at = self.playlist.playlist_synced_at(playlist_id).await?;
        if synced_at.is_some_and(|at| now.signed_duration_since(at) < FEED_TTL) {
            return Ok(());
        }
        self.sync_playlist(playlist_id, now).await
    }

    async fn sync_playlist(
        &self,
        playlist_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), PodcastError> {
        let ids = self.youtube.playlist_video_ids(playlist_id).await?;
        let settled = self.playlist.settled_video_ids(&ids).await?;
        let unsettled: Vec<String> = ids
            .iter()
            .filter(|id| !settled.contains(*id))
            .cloned()
            .collect();
        for page in unsettled.chunks(YOUTUBE_PAGE_SIZE) {
            let videos = self.youtube.videos(page).await?;
            self.playlist.save_videos(&videos, now).await?;
        }
        self.playlist.replace_playlist(playlist_id, &ids, now).await
    }
}

#[async_trait]
impl UseCases for Service {
    async fn shows(&self) -> (Vec<Show>, HashMap<String, Episode>) {
        Service::shows(self).await
    }

    async fn episodes(&self, show_id: &str, limit: i64) -> Option<(Show, Vec<Episode>)> {
        Service::episodes(self, show_id, limit).await
    }
}

#[cfg(test)]
#[path = "service_test.rs"]
mod tests;
