mod parsing;
mod rules;
mod types;

pub use parsing::{parse_iso_duration, parse_itunes_duration, parse_pub_date};
pub use rules::{
    format_length, https_only, newest_first, plain_text, playlist_episodes, truncate_chars,
    validate_shows,
};
pub use types::{BroadcastState, Episode, PodcastError, Show, YouTubeVideo};

use std::time::Duration;

use chrono::TimeDelta;

pub const FEED_TTL: TimeDelta = TimeDelta::hours(1);
pub const RETRY_AFTER: TimeDelta = TimeDelta::minutes(10);
pub const MAX_FEED_BYTES: usize = 16 << 20;
pub const SUMMARY_CHARS: usize = 300;
pub const MAX_EPISODES: usize = 200;
pub const YOUTUBE_PAGE_SIZE: usize = 50;
pub const MIN_EPISODE_LENGTH: Duration = Duration::from_secs(3 * 60);
