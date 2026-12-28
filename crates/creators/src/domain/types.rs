use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Youtube,
    Podcast,
    Blog,
    X,
    Instagram,
    Bluesky,
    Tiktok,
    Threads,
    Facebook,
    Linkedin,
    Reddit,
}

impl Platform {
    pub const PULLED: [Self; 6] = [
        Self::Youtube,
        Self::Podcast,
        Self::Blog,
        Self::X,
        Self::Instagram,
        Self::Bluesky,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Youtube => "youtube",
            Self::Podcast => "podcast",
            Self::Blog => "blog",
            Self::X => "x",
            Self::Instagram => "instagram",
            Self::Bluesky => "bluesky",
            Self::Tiktok => "tiktok",
            Self::Threads => "threads",
            Self::Facebook => "facebook",
            Self::Linkedin => "linkedin",
            Self::Reddit => "reddit",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::PULLED
            .into_iter()
            .find(|platform| platform.as_str() == value)
    }

    pub fn max_age(self) -> TimeDelta {
        match self {
            Self::X => TimeDelta::days(7),
            _ => TimeDelta::days(30),
        }
    }

    pub fn is_personal_stream(self) -> bool {
        matches!(self, Self::X | Self::Instagram | Self::Bluesky)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Account {
    pub platform: Platform,
    pub handle: String,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub feed: String,
}

impl Account {
    pub fn is_pulled(&self) -> bool {
        Platform::PULLED.contains(&self.platform)
            && (self.platform != Platform::Blog || !self.feed.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Creator {
    pub id: String,
    pub name: String,
    pub why: String,
    #[serde(default)]
    pub broad: bool,
    pub accounts: Vec<Account>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Concept {
    pub id: String,
    pub title: String,
    pub text: String,
    pub book: String,
    pub author: String,
    #[serde(default)]
    pub link: Option<ToolLink>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ToolLink {
    pub label: String,
    pub href: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub text: String,
    pub url: String,
    pub image_url: String,
    pub published_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub platform: Platform,
    pub handle: String,
    pub creator_id: String,
    pub entry: Entry,
}
