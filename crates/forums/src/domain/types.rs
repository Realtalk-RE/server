use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize, Serializer};
use uuid::Uuid;

pub type Category = String;

pub const CATEGORY_SINGLE_FAMILY: &str = "single-family";
pub const CATEGORY_MULTIFAMILY: &str = "multifamily";
pub const CATEGORY_SHORT_TERM: &str = "short-term";
pub const CATEGORY_FIXERS: &str = "fixers";
pub const CATEGORY_LAND: &str = "land";

pub type Sentiment = String;

pub const SENTIMENT_NONE: &str = "";
pub const SENTIMENT_UP: &str = "up";
pub const SENTIMENT_DOWN: &str = "down";

pub type ReactionKind = String;

pub const REACTION_LIKE: &str = "like";
pub const REACTION_BULL: &str = "bull";
pub const REACTION_BEAR: &str = "bear";

pub type EmbedKind = String;

pub const EMBED_PROPERTY: &str = "property";
pub const EMBED_CALCULATION: &str = "calculation";
pub const EMBED_BEFORE_AFTER: &str = "before_after";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ArticleSort {
    #[default]
    Top,
    Latest,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProfileTab {
    #[default]
    Unset,
    Posts,
    Replies,
    Articles,
}

impl ProfileTab {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unset => "",
            Self::Posts => "posts",
            Self::Replies => "replies",
            Self::Articles => "articles",
        }
    }
}

pub const MAX_BANNER_BYTES: usize = 1 << 20;
pub const MAX_DISPLAY_NAME_RUNES: usize = 50;
pub const MAX_BIO_RUNES: usize = 160;
pub const MAX_LOCATION_RUNES: usize = 40;
pub const MAX_SOCIAL_LINK_RUNES: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub account_id: Uuid,
    pub handle: String,
    pub avatar_url: String,
    pub display_name: String,
    pub bio: String,
    pub location: String,
    pub instagram: String,
    pub linkedin: String,
    pub x: String,
    pub youtube: String,
    pub website: String,
    pub banner_version: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Banner {
    pub content_type: String,
    pub image: Vec<u8>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct ProfileInput {
    pub handle: String,
    pub avatar_url: String,
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub location: Option<String>,
    pub instagram: Option<String>,
    pub linkedin: Option<String>,
    pub x: Option<String>,
    pub youtube: Option<String>,
    pub website: Option<String>,
}

fn go_float<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    const EXACT_INTEGER_LIMIT: f64 = 9_007_199_254_740_992.0;
    let negative_zero = *value == 0.0 && value.is_sign_negative();
    if value.fract() == 0.0 && value.abs() < EXACT_INTEGER_LIMIT && !negative_zero {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PropertyEmbed {
    pub listing_id: String,
    pub image: String,
    pub image_alt: String,
    pub near: String,
    #[serde(serialize_with = "go_float")]
    pub price: f64,
    #[serde(serialize_with = "go_float")]
    pub original_price: f64,
    pub specs: String,
    #[serde(serialize_with = "go_float")]
    pub rent: f64,
    #[serde(serialize_with = "go_float")]
    pub costs: f64,
    #[serde(serialize_with = "go_float")]
    pub cash_flow: f64,
    pub caption: String,
    pub date: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalculationEmbed {
    pub price: String,
    pub down: String,
    pub rate: String,
    pub rent: String,
    pub tax: String,
    pub ins: String,
    #[serde(flatten)]
    pub inputs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BeforeAfterEmbed {
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Embed {
    pub kind: EmbedKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub property: Option<PropertyEmbed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calculation: Option<CalculationEmbed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before_after: Option<BeforeAfterEmbed>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewPoll {
    pub options: Vec<String>,
    pub duration: TimeDelta,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewPost {
    pub category: Category,
    pub city_label: String,
    pub sentiment: Sentiment,
    pub body: String,
    pub embed: Option<Embed>,
    pub poll: Option<NewPoll>,
    pub thread: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PostEdit {
    pub body: String,
    pub sentiment: Sentiment,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PostRecord {
    pub id: Uuid,
    pub author_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub article_id: Option<Uuid>,
    pub episode_id: Option<String>,
    pub category: Category,
    pub city_label: String,
    pub sentiment: Sentiment,
    pub body: String,
    pub embed: Option<Embed>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollRecord {
    pub id: Uuid,
    pub post_id: Uuid,
    pub author_id: Uuid,
    pub ends_at: DateTime<Utc>,
    pub options: Vec<PollOptionRecord>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollOptionRecord {
    pub id: Uuid,
    pub position: i16,
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollOption {
    pub id: Uuid,
    pub label: String,
    pub votes: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Poll {
    pub id: Uuid,
    pub ends_at: DateTime<Utc>,
    pub options: Vec<PollOption>,
    pub my_vote: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReactionCounts {
    pub like: i64,
    pub bull: i64,
    pub bear: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Post {
    pub id: Uuid,
    pub author_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub article_id: Option<Uuid>,
    pub episode_id: String,
    pub handle: String,
    pub avatar_url: String,
    pub category: Category,
    pub city_label: String,
    pub sentiment: Sentiment,
    pub body: String,
    pub embed: Option<Embed>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub reactions: ReactionCounts,
    pub replies: i64,
    pub reposts: i64,
    pub shares: i64,
    pub views: i64,
    pub my_reaction: ReactionKind,
    pub reposted: bool,
    pub following: bool,
    pub poll: Option<Poll>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedQuery {
    pub category: Category,
    pub author: String,
    pub tab: ProfileTab,
    pub followed_only: bool,
    pub limit: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub post_id: Uuid,
    pub actor_handle: String,
    pub actor_avatar_url: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub read: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArticlePostsQuery {
    pub article_id: Uuid,
    pub sort: ArticleSort,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodePostsQuery {
    pub episode_id: String,
    pub sort: ArticleSort,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublicProfile {
    pub handle: String,
    pub avatar_url: String,
    pub display_name: String,
    pub bio: String,
    pub location: String,
    pub instagram: String,
    pub linkedin: String,
    pub x: String,
    pub youtube: String,
    pub website: String,
    pub joined_at: DateTime<Utc>,
    pub posts: i64,
    pub banner_version: i64,
    pub followers: i64,
    pub following: i64,
    pub is_following: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Member {
    pub handle: String,
    pub avatar_url: String,
    pub display_name: String,
    pub bio: String,
    pub followers: i64,
    pub following: i64,
    pub is_following: bool,
    pub role: String,
    pub market: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FollowState {
    pub following: bool,
    pub followers: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeopleQuery {
    pub text: String,
    pub role: String,
    pub market: String,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FollowListQuery {
    pub handle: String,
    pub limit: i64,
    pub offset: i64,
}
