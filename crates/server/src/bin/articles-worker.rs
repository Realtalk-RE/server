use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use rt_articles::{
    Article, ArticleService, ArticleStore, FeedItem, IngestStats, Rewriter, RewrittenArticle,
    Source,
};
use rt_core::db;

const RUN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const DRY_RUN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[tokio::main]
async fn main() {
    rt_core::logging::configure();
    if let Err(error) = run().await {
        tracing::error!(error = format!("{error:#}"), "Articles worker failed");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let mut sources = rt_articles::default_sources()?;
    sources.extend(rt_articles::feed_sources(&feed_urls(&env(
        "ARTICLE_FEED_URLS",
    ))));
    if std::env::args().nth(1).as_deref() == Some("--dry-run") {
        return dry_run(&sources).await;
    }

    let database = db::Config::from_env().context("database config")?;
    let claude = rt_articles::Config::from_env().context("anthropic config")?;
    let rewriter = Arc::new(rt_articles::AnthropicRewriter::new(claude)?);
    let work = async {
        let pool = db::open(&database).await.context("database connection")?;
        let mut service = ArticleService::new(
            Arc::new(rt_articles::RssAtomFetcher::new()?),
            rewriter,
            Arc::new(rt_articles::PostgresArticleStore::new(pool.clone())),
        );
        configure(&mut service)?;
        configure_pictures(&mut service)?;
        log_stats(&service.ingest(&sources).await);
        pool.close().await;
        anyhow::Ok(())
    };
    tokio::time::timeout(RUN_TIMEOUT, work)
        .await
        .context("articles worker timed out")?
}

fn configure_pictures(service: &mut ArticleService) -> anyhow::Result<()> {
    match rt_uploads::S3Store::from_env() {
        Ok(store) => {
            let downloader = Arc::new(rt_uploads::HttpPictureDownloader::new()?);
            service.images = Some(Arc::new(rt_uploads::ImageMirror::new(
                Arc::new(store),
                downloader,
            )));
            service.page_images = Some(Arc::new(rt_articles::OgImageFinder::new()?));
            Ok(())
        }
        Err(rt_uploads::UploadsError::NotConfigured) => {
            tracing::warn!("S3_* is not set; stories will be ingested without pictures");
            Ok(())
        }
        Err(error) => Err(error).context("picture storage"),
    }
}

async fn dry_run(sources: &[Source]) -> anyhow::Result<()> {
    let mut service = ArticleService::new(
        Arc::new(rt_articles::RssAtomFetcher::new()?),
        Arc::new(PrintingRewriter::default()),
        Arc::new(EmptyStore),
    );
    configure(&mut service)?;
    let stats = tokio::time::timeout(DRY_RUN_TIMEOUT, service.ingest(sources))
        .await
        .context("dry run timed out")?;
    log_stats(&stats);
    Ok(())
}

#[derive(Default)]
struct PrintingRewriter {
    printed: AtomicUsize,
}

#[async_trait]
impl Rewriter for PrintingRewriter {
    async fn rewrite(&self, item: &FeedItem) -> anyhow::Result<RewrittenArticle> {
        let number = self.printed.fetch_add(1, Ordering::Relaxed) + 1;
        println!(
            "{number:2}. [{}] {}\n    {}",
            item.source_outlet, item.title, item.source_url
        );
        Ok(RewrittenArticle {
            topic: "Investing".to_string(),
            headline: item.title.clone(),
            dek: "dry run".to_string(),
            ..Default::default()
        })
    }
}

struct EmptyStore;

#[async_trait]
impl ArticleStore for EmptyStore {
    async fn exists(&self, _: &str) -> anyhow::Result<bool> {
        Ok(false)
    }

    async fn insert(&self, _: &Article) -> anyhow::Result<()> {
        Ok(())
    }
}

fn configure(service: &mut ArticleService) -> anyhow::Result<()> {
    let token = env("X_BEARER_TOKEN").trim().to_string();
    if token.is_empty() {
        tracing::warn!("X_BEARER_TOKEN is not set; skipping X list sources");
    } else {
        service.add_fetcher(
            rt_articles::SOURCE_KIND_X_LIST,
            Arc::new(rt_articles::XListFetcher::new(token)?),
        );
    }
    if let Some(count) = positive("ARTICLE_MAX_PER_RUN", &env("ARTICLE_MAX_PER_RUN"))? {
        service.max_per_run = count;
    }
    if let Some(hours) = positive("ARTICLE_MAX_AGE_HOURS", &env("ARTICLE_MAX_AGE_HOURS"))? {
        service.max_age = Duration::from_secs(hours as u64 * 3600);
    }
    Ok(())
}

fn log_stats(stats: &IngestStats) {
    tracing::info!(
        fetched = stats.fetched,
        rewritten = stats.rewritten,
        already_seen = stats.already_seen,
        duplicate_story = stats.duplicate,
        off_topic = stats.off_topic,
        blocked = stats.blocked,
        too_old = stats.too_old,
        failed = stats.failed,
        ungrounded = stats.ungrounded,
        "Articles ingested"
    );
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn positive(name: &str, raw: &str) -> anyhow::Result<Option<usize>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    raw.parse::<usize>()
        .ok()
        .filter(|number| *number > 0)
        .map(Some)
        .with_context(|| format!("{name} must be a positive whole number"))
}

fn feed_urls(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_optional_settings() {
        assert_eq!(positive("N", " ").unwrap(), None);
        assert_eq!(positive("N", " 5 ").unwrap(), Some(5));
        assert!(positive("N", "0").is_err());
        assert!(positive("N", "x").is_err());
        assert_eq!(feed_urls(" a, ,b "), ["a", "b"]);
    }
}
