use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;

pub const MAX_VIDEOS: usize = 15;
pub const MIN_LONG_FORM_DURATION: Duration = Duration::from_secs(3 * 60);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BroadcastState {
    Live,
    Upcoming,
    None,
    #[default]
    Unknown,
}

impl BroadcastState {
    pub fn parse(value: &str) -> Self {
        match value {
            "live" => Self::Live,
            "upcoming" => Self::Upcoming,
            "none" => Self::None,
            _ => Self::Unknown,
        }
    }

    pub fn storable(&self) -> Option<&'static str> {
        match self {
            Self::Live => Some("live"),
            Self::Upcoming => Some("upcoming"),
            Self::None => Some("none"),
            Self::Unknown => Option::None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub state: BroadcastState,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub viewers: i64,
    pub thumbnail_url: String,
    pub large_thumbnail_url: String,
    pub published_at: Option<DateTime<Utc>>,
    pub duration: Duration,
    pub short: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedVideo {
    pub id: String,
    pub short: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelUploads {
    pub playlist_id: String,
    pub videos: Vec<FeedVideo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct VideoItem {
    pub id: String,
    pub title: String,
    pub url: String,
    pub thumbnail: String,
    pub duration: String,
    pub published_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    pub live: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub channel: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub viewers: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub thumbnail: String,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

type Cause = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum LiveError {
    #[error("unexpected status {0}")]
    UnexpectedStatus(u16),
    #[error("youtube: no channel matches YOUTUBE_CHANNEL_ID")]
    UnknownChannel,
    #[error("{0}")]
    Request(Cause),
    #[error("{0}")]
    Decode(String),
    #[error("{0}")]
    Database(Cause),
    #[error("{context}: {source}")]
    Context {
        context: &'static str,
        source: Box<LiveError>,
    },
}

impl LiveError {
    pub fn context(self, context: &'static str) -> Self {
        Self::Context {
            context,
            source: Box::new(self),
        }
    }
}

pub fn merge_videos(fresh: &[Video], previous: &[Video]) -> Vec<Video> {
    let mut seen = HashSet::new();
    fresh
        .iter()
        .chain(previous)
        .filter(|video| seen.insert(video.id.as_str()))
        .cloned()
        .collect()
}

pub fn newest_first(mut videos: Vec<Video>) -> Vec<Video> {
    videos.sort_by(|left, right| right.published_at.cmp(&left.published_at));
    videos
}

pub fn finished(video: &Video) -> bool {
    match video.state {
        BroadcastState::Upcoming => false,
        BroadcastState::Live => video.ended_at.is_some(),
        BroadcastState::None | BroadcastState::Unknown => true,
    }
}

pub fn too_short_for_long_form(video: &Video) -> bool {
    !video.duration.is_zero() && video.duration < MIN_LONG_FORM_DURATION
}

fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

pub fn to_video_item(video: &Video) -> VideoItem {
    VideoItem {
        id: video.id.clone(),
        title: video.title.clone(),
        url: watch_url(&video.id),
        thumbnail: video.thumbnail_url.clone(),
        duration: format_duration(video.duration),
        published_at: video
            .published_at
            .map(|time| time.to_rfc3339_opts(SecondsFormat::Secs, true))
            .unwrap_or_default(),
    }
}

fn format_duration(duration: Duration) -> String {
    if duration.is_zero() {
        return String::new();
    }
    let seconds = duration
        .saturating_add(Duration::from_millis(500))
        .as_secs();
    let (hours, minutes, secs) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

pub fn live_status(videos: &[Video]) -> Status {
    videos
        .iter()
        .find(|video| {
            video.state == BroadcastState::Live
                && video.started_at.is_some()
                && video.ended_at.is_none()
        })
        .map(|video| Status {
            live: true,
            title: video.title.clone(),
            channel: video.channel.clone(),
            url: watch_url(&video.id),
            viewers: video.viewers,
            thumbnail: video.thumbnail_url.clone(),
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use chrono::{TimeDelta, TimeZone};

    use super::*;

    fn start() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 12, 17, 0, 0).unwrap()
    }

    fn video(id: &str, state: BroadcastState) -> Video {
        Video {
            id: id.to_string(),
            state,
            ..Video::default()
        }
    }

    #[test]
    fn live_status_picks_only_a_stream_on_air_now() {
        let ended = Video {
            started_at: Some(start()),
            ended_at: Some(start() + TimeDelta::hours(1)),
            ..video("a", BroadcastState::Live)
        };
        for videos in [
            vec![],
            vec![video("a", BroadcastState::None)],
            vec![video("a", BroadcastState::Upcoming)],
            vec![ended],
        ] {
            assert_eq!(live_status(&videos), Status::default());
        }
        let on_air = Video {
            started_at: Some(start()),
            title: "On air".to_string(),
            channel: "RealTalk".to_string(),
            viewers: 184,
            ..video("b", BroadcastState::Live)
        };
        assert_eq!(
            live_status(&[video("a", BroadcastState::None), on_air]),
            Status {
                live: true,
                title: "On air".to_string(),
                channel: "RealTalk".to_string(),
                url: "https://www.youtube.com/watch?v=b".to_string(),
                viewers: 184,
                thumbnail: String::new(),
            }
        );
    }

    #[test]
    fn formats_durations() {
        for (seconds, want) in [(0, ""), (768, "12:48"), (3725, "1:02:05"), (9, "0:09")] {
            assert_eq!(format_duration(Duration::from_secs(seconds)), want);
        }
    }
}
