use std::sync::Arc;

use chrono::{DateTime, Utc};

use super::aggregate::follows;
use super::ports::PostReader;
use crate::domain::{Creator, Post, spread};

const PER_CREATOR: usize = 4;
const DEFAULT_LIMIT: usize = 40;
const MAX_LIMIT: usize = 100;

pub struct CreatorFeed {
    creators: Vec<Creator>,
    posts: Arc<dyn PostReader>,
}

impl CreatorFeed {
    pub fn new(creators: Vec<Creator>, posts: Arc<dyn PostReader>) -> Self {
        Self { creators, posts }
    }

    pub async fn latest(
        &self,
        limit: Option<usize>,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<(&Creator, Post)>> {
        let limit = limit
            .filter(|limit| *limit > 0)
            .unwrap_or(DEFAULT_LIMIT)
            .min(MAX_LIMIT);
        let posts = self
            .posts
            .newest(&follows(&self.creators, now), PER_CREATOR as i64)
            .await?;
        Ok(spread(posts, PER_CREATOR, limit)
            .into_iter()
            .filter_map(|post| {
                let creator = self.creators.iter().find(|one| one.id == post.creator_id)?;
                Some((creator, post))
            })
            .collect())
    }
}
