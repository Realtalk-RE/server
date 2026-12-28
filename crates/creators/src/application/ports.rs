use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::domain::{Account, Entry, Platform, Post};

pub struct Fetched {
    pub handle: String,
    pub entries: anyhow::Result<Vec<Entry>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Follow {
    pub platform: Platform,
    pub handle: String,
    pub since: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShowFeed {
    pub feed_url: String,
    pub artwork_url: String,
}

#[async_trait]
pub trait PostSource: Send + Sync {
    async fn recent(&self, accounts: &[Account]) -> Vec<Fetched>;
}

#[async_trait]
pub trait FeedReader: Send + Sync {
    async fn read(&self, feed_url: &str) -> anyhow::Result<Vec<Entry>>;
}

#[async_trait]
pub trait ShowFinder: Send + Sync {
    async fn feeds(&self, show_ids: &[String]) -> anyhow::Result<HashMap<String, ShowFeed>>;
}

#[async_trait]
pub trait PostStore: Send + Sync {
    async fn replace(
        &self,
        platform: Platform,
        handle: &str,
        posts: &[Post],
        fetched_at: DateTime<Utc>,
    ) -> anyhow::Result<()>;
    async fn prune(&self, follows: &[Follow]) -> anyhow::Result<u64>;
}

#[async_trait]
pub trait PostReader: Send + Sync {
    async fn newest(&self, follows: &[Follow], per_account: i64) -> anyhow::Result<Vec<Post>>;
}
