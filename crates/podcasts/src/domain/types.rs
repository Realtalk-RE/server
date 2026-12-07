use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Show {
    pub id: String,
    pub name: String,
    pub note: String,
    pub tone: String,
    pub icon: String,
    pub feed_url: String,
    pub playlist_id: String,
}

#[derive(Debug, Clone, Default)]
pub struct Episode {
    pub id: String,
    pub show_id: String,
    pub title: String,
    pub summary: String,
    pub published_at: Option<DateTime<Utc>>,
    pub duration: Duration,
    pub audio_url: String,
    pub link: String,
    pub thumbnail: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BroadcastState {
    #[default]
    None,
    Live,
    Upcoming,
}

impl BroadcastState {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(Self::None),
            "live" => Some(Self::Live),
            "upcoming" => Some(Self::Upcoming),
            _ => Option::None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Live => "live",
            Self::Upcoming => "upcoming",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct YouTubeVideo {
    pub id: String,
    pub title: String,
    pub description: String,
    pub channel_title: String,
    pub published_at: Option<DateTime<Utc>>,
    pub duration: Duration,
    pub state: BroadcastState,
    pub thumbnail_url: String,
    pub large_thumbnail_url: String,
}

type Cause = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum PodcastError {
    #[error("youtube: YOUTUBE_API_KEY is not set")]
    YouTubeDisabled,
    #[error("unexpected status {0}")]
    UnexpectedStatus(u16),
    #[error("{0}")]
    Request(Cause),
    #[error("{0}")]
    Parse(String),
    #[error("{0}")]
    Database(Cause),
    #[error("{0}")]
    InvalidShows(String),
    #[error("{context}: {source}")]
    Context {
        context: String,
        source: Box<PodcastError>,
    },
    #[error("{0}\n{1}")]
    Joined(Box<PodcastError>, Box<PodcastError>),
}

impl PodcastError {
    pub fn context(self, context: impl Into<String>) -> Self {
        Self::Context {
            context: context.into(),
            source: Box::new(self),
        }
    }
}
