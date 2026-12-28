use std::sync::Arc;

use chrono::{DateTime, Utc};

use super::ports::{Follow, PostSource, PostStore};
use crate::domain::{Account, Creator, Platform, Post, clean_entry, screen};

const KEPT_PER_ACCOUNT: usize = 10;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunStats {
    pub accounts: usize,
    pub failed: usize,
    pub kept: usize,
    pub filtered: usize,
    pub pruned: u64,
}

pub struct Aggregator {
    creators: Vec<Creator>,
    store: Arc<dyn PostStore>,
    sources: Vec<(Platform, Arc<dyn PostSource>)>,
}

impl Aggregator {
    pub fn new(creators: Vec<Creator>, store: Arc<dyn PostStore>) -> Self {
        Self {
            creators,
            store,
            sources: Vec::new(),
        }
    }

    pub fn add_source(&mut self, platform: Platform, source: Arc<dyn PostSource>) {
        self.sources.push((platform, source));
    }

    pub async fn run(&self, now: DateTime<Utc>) -> anyhow::Result<RunStats> {
        let mut stats = RunStats::default();
        for (platform, source) in &self.sources {
            let accounts = self.accounts_on(*platform);
            if accounts.is_empty() {
                continue;
            }
            for fetched in source.recent(&accounts).await {
                stats.accounts += 1;
                let entries = match fetched.entries {
                    Ok(entries) => entries,
                    Err(error) => {
                        stats.failed += 1;
                        tracing::warn!(
                            platform = platform.as_str(),
                            handle = %fetched.handle,
                            error = format!("{error:#}"),
                            "Creator account not read"
                        );
                        continue;
                    }
                };
                let Some(creator) = self.owner(*platform, &fetched.handle) else {
                    continue;
                };
                let recent: Vec<_> = entries
                    .into_iter()
                    .filter(|entry| {
                        entry.published_at <= now && entry.published_at > now - platform.max_age()
                    })
                    .collect();
                let found = recent.len();
                let mut posts: Vec<Post> = recent
                    .into_iter()
                    .filter_map(clean_entry)
                    .filter_map(|entry| screen(entry, *platform, creator.broad))
                    .map(|entry| Post {
                        platform: *platform,
                        handle: fetched.handle.clone(),
                        creator_id: creator.id.clone(),
                        entry,
                    })
                    .collect();
                stats.filtered += found - posts.len();
                posts.sort_by_key(|post| std::cmp::Reverse(post.entry.published_at));
                posts.truncate(KEPT_PER_ACCOUNT);
                stats.kept += posts.len();
                self.store
                    .replace(*platform, &fetched.handle, &posts, now)
                    .await?;
            }
        }
        stats.pruned = self.store.prune(&follows(&self.creators, now)).await?;
        Ok(stats)
    }

    fn accounts_on(&self, platform: Platform) -> Vec<Account> {
        self.creators
            .iter()
            .flat_map(|creator| &creator.accounts)
            .filter(|account| account.platform == platform && account.is_pulled())
            .cloned()
            .collect()
    }

    fn owner(&self, platform: Platform, handle: &str) -> Option<&Creator> {
        self.creators.iter().find(|creator| {
            creator
                .accounts
                .iter()
                .any(|account| account.platform == platform && account.handle == handle)
        })
    }
}

pub fn follows(creators: &[Creator], now: DateTime<Utc>) -> Vec<Follow> {
    creators
        .iter()
        .flat_map(|creator| &creator.accounts)
        .filter(|account| account.is_pulled())
        .map(|account| Follow {
            platform: account.platform,
            handle: account.handle.clone(),
            since: now - account.platform.max_age(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use anyhow::anyhow;
    use async_trait::async_trait;
    use chrono::{TimeDelta, TimeZone};

    use super::*;
    use crate::application::{
        BlogSource, FeedReader, Fetched, PodcastSource, ShowFeed, ShowFinder,
    };
    use crate::domain::Entry;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 28, 12, 0, 0).unwrap()
    }

    fn entry(title: &str, age: TimeDelta) -> Entry {
        Entry {
            id: title.to_string(),
            title: title.to_string(),
            text: String::new(),
            url: String::new(),
            image_url: String::new(),
            published_at: now() - age,
        }
    }

    fn linked(title: &str, age: TimeDelta) -> Entry {
        Entry {
            url: format!("https://blog.test/{}", title.len()),
            ..entry(title, age)
        }
    }

    fn creator(id: &str, platform: Platform, handle: &str, feed: &str) -> Creator {
        Creator {
            id: id.to_string(),
            name: id.to_string(),
            why: "Fits.".to_string(),
            broad: false,
            accounts: vec![Account {
                platform,
                handle: handle.to_string(),
                url: format!("https://page.test/{handle}"),
                title: String::new(),
                feed: feed.to_string(),
            }],
        }
    }

    #[derive(Default)]
    struct MemoryStore {
        saved: Mutex<HashMap<String, Vec<Post>>>,
        pruned: Mutex<Vec<Follow>>,
    }

    #[async_trait]
    impl PostStore for MemoryStore {
        async fn replace(
            &self,
            _: Platform,
            handle: &str,
            posts: &[Post],
            _: DateTime<Utc>,
        ) -> anyhow::Result<()> {
            let mut saved = self.saved.lock().unwrap();
            saved.insert(handle.to_string(), posts.to_vec());
            Ok(())
        }

        async fn prune(&self, follows: &[Follow]) -> anyhow::Result<u64> {
            *self.pruned.lock().unwrap() = follows.to_vec();
            Ok(1)
        }
    }

    struct Feeds(HashMap<&'static str, Vec<Entry>>);

    #[async_trait]
    impl FeedReader for Feeds {
        async fn read(&self, feed_url: &str) -> anyhow::Result<Vec<Entry>> {
            self.0
                .get(feed_url)
                .cloned()
                .ok_or_else(|| anyhow!("status 503"))
        }
    }

    struct Shows;

    #[async_trait]
    impl ShowFinder for Shows {
        async fn feeds(&self, ids: &[String]) -> anyhow::Result<HashMap<String, ShowFeed>> {
            assert_eq!(ids, ["1", "2"]);
            let show = ShowFeed {
                feed_url: "https://show.test/feed".to_string(),
                artwork_url: "https://show.test/art.jpg".to_string(),
            };
            Ok(HashMap::from([("1".to_string(), show)]))
        }
    }

    struct Nothing;

    #[async_trait]
    impl PostSource for Nothing {
        async fn recent(&self, _: &[Account]) -> Vec<Fetched> {
            panic!("no account is on this platform")
        }
    }

    #[tokio::test]
    async fn keeps_fresh_fitting_posts_and_survives_a_dead_feed() {
        let hour = TimeDelta::hours(1);
        let feeds = Feeds(HashMap::from([(
            "https://blog.test/feed",
            vec![
                linked("Old deal", TimeDelta::days(31)),
                linked("From the future", -hour),
                linked("Enroll now", hour),
                linked("Second", hour * 2),
                linked("Newest", hour),
            ],
        )]));
        let store = Arc::new(MemoryStore::default());
        let creators = vec![
            creator(
                "good",
                Platform::Blog,
                "blog.test",
                "https://blog.test/feed",
            ),
            creator(
                "dead",
                Platform::Blog,
                "dead.test",
                "https://dead.test/feed",
            ),
            creator("unlisted", Platform::Blog, "nofeed.test", ""),
            creator("tok", Platform::Tiktok, "tok", ""),
        ];
        let mut aggregator = Aggregator::new(creators, store.clone());
        aggregator.add_source(
            Platform::Blog,
            Arc::new(BlogSource {
                reader: Arc::new(feeds),
            }),
        );
        aggregator.add_source(Platform::X, Arc::new(Nothing));

        let stats = aggregator.run(now()).await.unwrap();

        assert_eq!(
            stats,
            RunStats {
                accounts: 2,
                failed: 1,
                kept: 2,
                filtered: 1,
                pruned: 1
            }
        );
        let saved = store.saved.lock().unwrap();
        assert_eq!(saved.len(), 1);
        let titles: Vec<_> = saved["blog.test"]
            .iter()
            .map(|post| post.entry.title.as_str())
            .collect();
        assert_eq!(titles, ["Newest", "Second"]);
        let kept: Vec<_> = store
            .pruned
            .lock()
            .unwrap()
            .iter()
            .map(|follow| follow.handle.clone())
            .collect();
        assert_eq!(kept, ["blog.test", "dead.test"]);
    }

    #[tokio::test]
    async fn podcast_episodes_borrow_the_show_page_and_artwork() {
        let store = Arc::new(MemoryStore::default());
        let creators = vec![
            creator("one", Platform::Podcast, "1", ""),
            creator("two", Platform::Podcast, "2", ""),
        ];
        let mut aggregator = Aggregator::new(creators, store.clone());
        aggregator.add_source(
            Platform::Podcast,
            Arc::new(PodcastSource {
                finder: Arc::new(Shows),
                reader: Arc::new(Feeds(HashMap::from([(
                    "https://show.test/feed",
                    vec![entry("Episode", TimeDelta::hours(1))],
                )]))),
            }),
        );
        let stats = aggregator.run(now()).await.unwrap();
        assert_eq!((stats.kept, stats.failed), (1, 1));
        let saved = store.saved.lock().unwrap();
        assert_eq!(saved["1"][0].entry.url, "https://page.test/1");
        assert_eq!(saved["1"][0].entry.image_url, "https://show.test/art.jpg");
    }
}
