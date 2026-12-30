mod body;
mod edit;
mod filter;
mod gourl;
mod presentation;
mod review;
mod sources;
mod story;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use body::{decode_body, encode_body, stack_sections};
pub use edit::clean_edit;
pub use filter::{canonical_url, is_blocked, mentions_real_estate, same_story, title_words};
pub use gourl::{GoUrl, path_escape, query_value};
pub use presentation::{id_from_slug, read_minutes, relative_time, slug, slug_of};
pub use review::ReviewConfig;
pub use sources::{SOURCE_KIND_FEED, SOURCE_KIND_X_LIST, Source, feed_sources};
pub use story::{CITATION_HEADING, citation, clip, ground, with_citation};

pub const LAYOUT_STACK: &str = "stack";
pub const LAYOUT_IMAGE_LEFT: &str = "image-left";
pub const LAYOUT_IMAGE_RIGHT: &str = "image-right";
pub const LAYOUT_TEXT_LEFT: &str = "text-left";
pub const LAYOUT_TEXT_RIGHT: &str = "text-right";
pub const LAYOUTS: [&str; 5] = [
    LAYOUT_STACK,
    LAYOUT_IMAGE_LEFT,
    LAYOUT_IMAGE_RIGHT,
    LAYOUT_TEXT_LEFT,
    LAYOUT_TEXT_RIGHT,
];
pub const TOPICS: [&str; 5] = ["Local", "Market", "Policy", "Rates", "Investing"];

pub const DEFAULT_EDITORIAL_LIST_LIMIT: i64 = 30;
pub const MAX_EDITORIAL_LIST_LIMIT: i64 = 100;
pub const DEFAULT_REVISION_LIST_LIMIT: i64 = 20;
pub const MAX_REVISION_LIST_LIMIT: i64 = 50;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    PendingReview,
    Published,
    Rejected,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PendingReview => "pending_review",
            Self::Published => "published",
            Self::Rejected => "rejected",
        }
    }

    pub fn parse(value: &str) -> Result<Self, EditorialError> {
        [Self::PendingReview, Self::Published, Self::Rejected]
            .into_iter()
            .find(|status| status.as_str() == value)
            .ok_or(EditorialError::InvalidStatus)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EditChannel {
    #[default]
    Site,
    Claude,
}

impl EditChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Site => "site",
            Self::Claude => "claude",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditAuthor {
    pub clerk_user_id: String,
    pub via: EditChannel,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    #[serde(default, deserialize_with = "rt_core::web::null_as_default")]
    pub layout: String,
    #[serde(default, deserialize_with = "rt_core::web::null_as_default")]
    pub parts: Vec<Block>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    #[serde(
        default,
        deserialize_with = "rt_core::web::null_as_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub heading: String,
    #[serde(
        default,
        deserialize_with = "rt_core::web::null_as_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Image>,
}

impl Block {
    pub fn heading(heading: impl Into<String>) -> Self {
        Self {
            heading: heading.into(),
            ..Self::default()
        }
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    #[serde(default, deserialize_with = "rt_core::web::null_as_default")]
    pub url: String,
    #[serde(default, deserialize_with = "rt_core::web::null_as_default")]
    pub alt: String,
    #[serde(
        default,
        deserialize_with = "rt_core::web::null_as_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub caption: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArticleEdit {
    pub topic: String,
    pub headline: String,
    pub dek: String,
    pub body: Vec<Section>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Article {
    pub id: Uuid,
    pub source_url: String,
    pub source_outlet: String,
    pub topic: String,
    pub headline: String,
    pub dek: String,
    pub sentiment: String,
    pub sentiment_label: String,
    pub body: Vec<Section>,
    pub status: Status,
    pub published_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SitemapStory {
    pub id: Uuid,
    pub headline: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Revision {
    pub id: Uuid,
    pub article_id: Uuid,
    pub content: ArticleEdit,
    pub edited_by: String,
    pub edited_via: EditChannel,
    pub saved_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedItem {
    pub source_url: String,
    pub source_outlet: String,
    pub title: String,
    pub summary: String,
    pub image_url: String,
    pub published_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RewrittenArticle {
    pub topic: String,
    pub headline: String,
    pub dek: String,
    pub sentiment: String,
    pub sentiment_label: String,
    pub body: Vec<Block>,
}

#[derive(Debug, thiserror::Error)]
pub enum EditorialError {
    #[error("{0}")]
    InvalidEdit(String),
    #[error("invalid article status")]
    InvalidStatus,
    #[error("article not found")]
    ArticleNotFound,
    #[error("revision not found")]
    RevisionNotFound,
    #[error(transparent)]
    Store(#[from] anyhow::Error),
}
