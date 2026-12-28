use std::future::Future;
use std::sync::Arc;

use anyhow::anyhow;
use async_trait::async_trait;
use futures::StreamExt;

use super::ports::{FeedReader, Fetched, PostSource, ShowFeed, ShowFinder};
use crate::domain::{Account, Entry};

const AT_ONCE: usize = 4;

pub(crate) async fn one_at_a_time<'a, F, Work>(accounts: &'a [Account], fetch: F) -> Vec<Fetched>
where
    F: Fn(&'a Account) -> Work,
    Work: Future<Output = anyhow::Result<Vec<Entry>>>,
{
    let mut work = Vec::with_capacity(accounts.len());
    for account in accounts {
        let entries = fetch(account);
        work.push(async move {
            Fetched {
                handle: account.handle.clone(),
                entries: entries.await,
            }
        });
    }
    futures::stream::iter(work)
        .buffer_unordered(AT_ONCE)
        .collect()
        .await
}

pub struct BlogSource {
    pub reader: Arc<dyn FeedReader>,
}

#[async_trait]
impl PostSource for BlogSource {
    async fn recent(&self, accounts: &[Account]) -> Vec<Fetched> {
        one_at_a_time(accounts, |account| self.reader.read(&account.feed)).await
    }
}

pub struct PodcastSource {
    pub finder: Arc<dyn ShowFinder>,
    pub reader: Arc<dyn FeedReader>,
}

impl PodcastSource {
    async fn episodes(
        &self,
        account: &Account,
        show: Option<ShowFeed>,
    ) -> anyhow::Result<Vec<Entry>> {
        let show =
            show.ok_or_else(|| anyhow!("Apple lists no feed for show {}", account.handle))?;
        let mut entries = self.reader.read(&show.feed_url).await?;
        for entry in &mut entries {
            if entry.url.is_empty() {
                entry.url = account.url.clone();
            }
            if entry.image_url.is_empty() {
                entry.image_url = show.artwork_url.clone();
            }
        }
        Ok(entries)
    }
}

#[async_trait]
impl PostSource for PodcastSource {
    async fn recent(&self, accounts: &[Account]) -> Vec<Fetched> {
        let ids: Vec<String> = accounts.iter().map(|one| one.handle.clone()).collect();
        match self.finder.feeds(&ids).await {
            Ok(shows) => {
                one_at_a_time(accounts, |account| {
                    self.episodes(account, shows.get(&account.handle).cloned())
                })
                .await
            }
            Err(error) => ids
                .into_iter()
                .map(|handle| Fetched {
                    handle,
                    entries: Err(anyhow!("{error:#}")),
                })
                .collect(),
        }
    }
}
