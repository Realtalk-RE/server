use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, ensure};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use rt_creators::{
    Aggregator, AppleShowFinder, BlogSource, BlueskySource, Follow, InstagramSource, Platform,
    PodcastSource, Post, PostStore, PostgresPostStore, RunStats, XSource, YouTubeSource,
};
use rt_server::adapters::{BlogFeeds, PodcastFeeds};

const RUN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[tokio::main]
async fn main() {
    rt_core::logging::configure();
    if let Err(error) = run().await {
        tracing::error!(error = format!("{error:#}"), "Creators worker failed");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let store: Arc<dyn PostStore> = if std::env::args().nth(1).as_deref() == Some("--dry-run") {
        Arc::new(PrintingStore)
    } else {
        let config = db::Config::from_env().context("database config")?;
        let pool = db::open(&config).await.context("database connection")?;
        Arc::new(PostgresPostStore::new(pool))
    };
    let mut aggregator = Aggregator::new(
        rt_creators::default_creators().context("creator directory")?,
        store,
    );
    add_sources(&mut aggregator)?;
    let stats = tokio::time::timeout(RUN_TIMEOUT, aggregator.run(Utc::now()))
        .await
        .context("creators worker timed out")??;
    report(&stats)
}

fn add_sources(aggregator: &mut Aggregator) -> anyhow::Result<()> {
    aggregator.add_source(
        Platform::Blog,
        Arc::new(BlogSource {
            reader: Arc::new(BlogFeeds(rt_articles::RssAtomFetcher::new()?)),
        }),
    );
    aggregator.add_source(
        Platform::Podcast,
        Arc::new(PodcastSource {
            finder: Arc::new(AppleShowFinder::new()?),
            reader: Arc::new(PodcastFeeds(rt_podcasts::RssReader::new())),
        }),
    );
    aggregator.add_source(Platform::Bluesky, Arc::new(BlueskySource::new()?));
    match setting("YOUTUBE_API_KEY") {
        Some(key) => {
            aggregator.add_source(Platform::Youtube, Arc::new(YouTubeSource::new(key)?));
        }
        None => tracing::warn!("YOUTUBE_API_KEY is not set; skipping YouTube creators"),
    }
    match setting("X_BEARER_TOKEN") {
        Some(token) => aggregator.add_source(Platform::X, Arc::new(XSource::new(token)?)),
        None => tracing::warn!("X_BEARER_TOKEN is not set; skipping X creators"),
    }
    match (
        setting("INSTAGRAM_ACCESS_TOKEN"),
        setting("INSTAGRAM_BUSINESS_ID"),
    ) {
        (Some(token), Some(id)) => aggregator.add_source(
            Platform::Instagram,
            Arc::new(InstagramSource::new(token, id)?),
        ),
        _ => tracing::warn!(
            "INSTAGRAM_ACCESS_TOKEN and INSTAGRAM_BUSINESS_ID are not both set; skipping Instagram creators"
        ),
    }
    Ok(())
}

fn setting(name: &str) -> Option<String> {
    let value = std::env::var(name).ok()?.trim().to_string();
    (!value.is_empty()).then_some(value)
}

fn report(stats: &RunStats) -> anyhow::Result<()> {
    tracing::info!(
        accounts = stats.accounts,
        failed = stats.failed,
        kept = stats.kept,
        filtered = stats.filtered,
        pruned = stats.pruned,
        "Creator posts gathered"
    );
    ensure!(
        stats.accounts == 0 || stats.failed < stats.accounts,
        "every creator account failed"
    );
    Ok(())
}

struct PrintingStore;

#[async_trait]
impl PostStore for PrintingStore {
    async fn replace(
        &self,
        platform: Platform,
        handle: &str,
        posts: &[Post],
        _: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        println!("[{}] {handle}: {} posts", platform.as_str(), posts.len());
        for post in posts {
            let words = if post.entry.title.is_empty() {
                &post.entry.text
            } else {
                &post.entry.title
            };
            println!(
                "    {}  {words}\n                {}",
                post.entry.published_at.format("%Y-%m-%d"),
                post.entry.url
            );
        }
        Ok(())
    }

    async fn prune(&self, _: &[Follow]) -> anyhow::Result<u64> {
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_fails_only_when_nothing_could_be_read() {
        let stats = |accounts, failed| RunStats {
            accounts,
            failed,
            ..RunStats::default()
        };
        assert!(report(&stats(3, 2)).is_ok());
        assert!(report(&stats(0, 0)).is_ok());
        assert!(report(&stats(3, 3)).is_err());
    }
}
