use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use uuid::Uuid;

use super::{ArticleStore, FeedFetcher, NotRealEstate, PageImageFinder, PictureMirror, Rewriter};
use crate::domain::{
    Article, Block, FeedItem, Image, LAYOUT_STACK, SOURCE_KIND_FEED, Section, Source, Status,
    canonical_url, ground, is_blocked, mentions_real_estate, same_story, stack_sections,
    title_words, with_citation,
};

pub const DEFAULT_MAX_AGE: Duration = Duration::from_secs(72 * 60 * 60);
pub const DEFAULT_MAX_PER_RUN: usize = 30;
const MAX_FAILURES_IN_A_ROW: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IngestStats {
    pub fetched: usize,
    pub blocked: usize,
    pub off_topic: usize,
    pub too_old: usize,
    pub duplicate: usize,
    pub already_seen: usize,
    pub rewritten: usize,
    pub failed: usize,
    pub ungrounded: usize,
}

enum Outcome {
    Failed,
    Exists,
    Rewritten,
    Ungrounded,
    OffTopic,
}

type IdSource = Box<dyn Fn() -> Uuid + Send + Sync>;
type Clock = Box<dyn Fn() -> DateTime<Utc> + Send + Sync>;

pub struct ArticleService {
    fetchers: HashMap<String, Arc<dyn FeedFetcher>>,
    rewriter: Arc<dyn Rewriter>,
    store: Arc<dyn ArticleStore>,
    new_id: IdSource,
    now: Clock,
    pub max_age: Duration,
    pub max_per_run: usize,
    pub page_images: Option<Arc<dyn PageImageFinder>>,
    pub images: Option<Arc<dyn PictureMirror>>,
}

impl ArticleService {
    pub fn new(
        fetcher: Arc<dyn FeedFetcher>,
        rewriter: Arc<dyn Rewriter>,
        store: Arc<dyn ArticleStore>,
    ) -> Self {
        Self {
            fetchers: HashMap::from([(SOURCE_KIND_FEED.to_string(), fetcher)]),
            rewriter,
            store,
            new_id: Box::new(Uuid::new_v4),
            now: Box::new(Utc::now),
            max_age: DEFAULT_MAX_AGE,
            max_per_run: DEFAULT_MAX_PER_RUN,
            page_images: None,
            images: None,
        }
    }

    pub fn with_clock(mut self, now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.now = Box::new(now);
        self
    }

    pub fn with_ids(mut self, new_id: impl Fn() -> Uuid + Send + Sync + 'static) -> Self {
        self.new_id = Box::new(new_id);
        self
    }

    pub fn add_fetcher(&mut self, kind: &str, fetcher: Arc<dyn FeedFetcher>) {
        self.fetchers.insert(kind.to_string(), fetcher);
    }

    pub async fn ingest(&self, sources: &[Source]) -> IngestStats {
        let mut stats = IngestStats::default();
        let mut candidates = Vec::new();
        for source in sources {
            let Some(fetcher) = self.fetchers.get(&source.kind) else {
                tracing::warn!(source = %source.name, kind = %source.kind, "No fetcher for source; skipping");
                continue;
            };
            tracing::info!(source = %source.name, "Fetching source");
            let items = match fetcher.fetch_items(&source.url).await {
                Ok(items) => items,
                Err(error) => {
                    tracing::error!(source = %source.name, error = %format!("{error:#}"), "Fetch source");
                    continue;
                }
            };
            let count = items.len();
            stats.fetched += count;
            let kept = self.keep(source, source.label_outlet(items), &mut stats);
            tracing::info!(source = %source.name, items = count, kept = kept.len(), "Fetched source");
            candidates.extend(kept);
        }
        candidates.sort_by_key(|item| Reverse(item.published_at));

        let mut seen_urls = HashSet::new();
        let mut seen_titles: Vec<HashSet<String>> = Vec::new();
        let mut failures_in_a_row = 0;
        for item in candidates {
            if failures_in_a_row >= MAX_FAILURES_IN_A_ROW {
                tracing::error!(failures_in_a_row, "Stopping run: rewrites keep failing");
                break;
            }
            if self.max_per_run > 0 && stats.rewritten >= self.max_per_run {
                break;
            }
            if !seen_urls.insert(item.source_url.clone()) {
                stats.duplicate += 1;
                continue;
            }
            let words = title_words(&item.title);
            if seen_titles
                .iter()
                .any(|earlier| same_story(&words, earlier))
            {
                stats.duplicate += 1;
                continue;
            }
            seen_titles.push(words);
            match self.ingest_item(&item).await {
                Outcome::Exists => stats.already_seen += 1,
                Outcome::Rewritten => {
                    stats.rewritten += 1;
                    failures_in_a_row = 0;
                }
                Outcome::Failed => {
                    stats.failed += 1;
                    failures_in_a_row += 1;
                }
                Outcome::Ungrounded => {
                    stats.ungrounded += 1;
                    failures_in_a_row = 0;
                }
                Outcome::OffTopic => {
                    stats.off_topic += 1;
                    failures_in_a_row = 0;
                }
            }
        }
        stats
    }

    fn keep(
        &self,
        source: &Source,
        items: Vec<FeedItem>,
        stats: &mut IngestStats,
    ) -> Vec<FeedItem> {
        let cutoff = TimeDelta::from_std(self.max_age)
            .ok()
            .filter(|age| !age.is_zero())
            .and_then(|age| (self.now)().checked_sub_signed(age));
        let mut kept = Vec::with_capacity(items.len());
        for mut item in items {
            item.source_url = canonical_url(&item.source_url);
            let too_old = matches!(
                (cutoff, item.published_at),
                (Some(cutoff), Some(published)) if published < cutoff
            );
            if is_blocked(&item) {
                stats.blocked += 1;
            } else if too_old {
                stats.too_old += 1;
            } else if source.broad && !mentions_real_estate(&item) {
                stats.off_topic += 1;
            } else {
                kept.push(item);
            }
        }
        kept
    }

    async fn ingest_item(&self, item: &FeedItem) -> Outcome {
        let source_url = item.source_url.as_str();
        match self.store.exists(source_url).await {
            Ok(true) => return Outcome::Exists,
            Ok(false) => {}
            Err(error) => {
                tracing::error!(source_url, error = %format!("{error:#}"), "Check article exists");
                return Outcome::Failed;
            }
        }
        tracing::info!(source_url, title = %item.title, "Rewriting article");
        let rewritten = match self.rewriter.rewrite(item).await {
            Ok(rewritten) => rewritten,
            Err(error) if error.is::<NotRealEstate>() => {
                tracing::info!(source_url, title = %item.title, "Dropping item that is not about real estate");
                return Outcome::OffTopic;
            }
            Err(error) => {
                tracing::error!(source_url, error = %format!("{error:#}"), "Rewrite article");
                return Outcome::Failed;
            }
        };
        let Some(rewritten) = ground(item, rewritten) else {
            tracing::warn!(
                source_url,
                reason = "rewrite states a number the source doesn't",
                "Dropping rewrite"
            );
            return Outcome::Ungrounded;
        };
        tracing::info!(source_url, "Rewrote article");

        let published_at = item.published_at.unwrap_or_else(|| (self.now)());
        let id = (self.new_id)();
        let mut body = self.picture_section(id, item).await;
        body.extend(stack_sections(with_citation(rewritten.body, item)));
        let article = Article {
            id,
            source_url: item.source_url.clone(),
            source_outlet: item.source_outlet.clone(),
            topic: rewritten.topic,
            headline: rewritten.headline,
            dek: rewritten.dek,
            sentiment: rewritten.sentiment,
            sentiment_label: rewritten.sentiment_label,
            body,
            status: Status::Published,
            published_at,
        };
        if let Err(error) = self.store.insert(&article).await {
            tracing::error!(source_url, error = %format!("{error:#}"), "Insert article");
            return Outcome::Failed;
        }
        Outcome::Rewritten
    }

    async fn picture_section(&self, article_id: Uuid, item: &FeedItem) -> Vec<Section> {
        match self.story_picture(article_id, item).await {
            Some(image) => vec![Section {
                layout: LAYOUT_STACK.to_string(),
                parts: vec![Block {
                    image: Some(image),
                    ..Block::default()
                }],
            }],
            None => Vec::new(),
        }
    }

    async fn story_picture(&self, article_id: Uuid, item: &FeedItem) -> Option<Image> {
        let alt = item.title.split_whitespace().collect::<Vec<_>>().join(" ");
        let images = self.images.as_ref()?;
        if alt.is_empty() {
            return None;
        }
        let source_url = item.source_url.as_str();
        let mut source = item.image_url.clone();
        if source.is_empty()
            && let Some(page_images) = &self.page_images
        {
            match page_images.page_image(source_url).await {
                Ok(found) => source = found,
                Err(error) => {
                    tracing::warn!(source_url, error = %format!("{error:#}"), "Find story picture on source page");
                }
            }
        }
        if source.is_empty() {
            return None;
        }
        match images.mirror(article_id, &source).await {
            Ok(url) => Some(Image {
                url,
                alt,
                caption: String::new(),
            }),
            Err(error) => {
                tracing::warn!(source_url, picture_url = %source, error = %error, "Skip story picture");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
