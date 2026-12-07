use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use rt_notifications::{DigestArticle, DigestArticles};
use uuid::Uuid;

const RUN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[tokio::main]
async fn main() {
    rt_core::logging::configure();
    let result = match parse_send(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(send) => tokio::time::timeout(RUN_TIMEOUT, run(send))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("article digest timed out"))),
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        tracing::error!(error = format!("{error:#}"), "Article digest failed");
        std::process::exit(1);
    }
}

fn parse_send(args: &[String]) -> anyhow::Result<bool> {
    let mut send = false;
    for arg in args {
        match arg.as_str() {
            "-send" | "--send" | "-send=true" | "--send=true" => send = true,
            "-send=false" | "--send=false" => send = false,
            other => bail!("unknown argument {other:?}; the only flag is --send"),
        }
    }
    Ok(send)
}

async fn run(send: bool) -> anyhow::Result<()> {
    let site_url = std::env::var("BASE_URL")
        .unwrap_or_default()
        .trim()
        .to_string();
    if site_url.is_empty() {
        bail!("BASE_URL is required");
    }
    let database = db::Config::from_env().context("database config")?;
    let clerk = rt_auth::ClerkConfig::from_env().context("clerk config")?;
    let resend = rt_notifications::Config::from_env().context("resend config")?;
    let directory = rt_auth::ClerkEmailDirectory::new(&clerk).context("clerk email directory")?;
    let sender = rt_notifications::ResendEmailSender::new(resend)?;
    let pool = db::open(&database).await.context("database connection")?;

    let digest = rt_notifications::Digest::new(
        Arc::new(ArticleSource(rt_articles::PostgresArticleStore::new(
            pool.clone(),
        ))),
        Arc::new(rt_notifications::PostgresPreferenceStore::new(pool.clone())),
        Arc::new(directory),
        Arc::new(sender),
        site_url,
        !send,
    );
    let (result, outcome) = digest.run().await;
    tracing::info!(
        send,
        articles = result.articles,
        recipients = result.recipients,
        sent = result.sent,
        skipped = result.skipped,
        failed = result.failed,
        "Article digest"
    );
    pool.close().await;
    outcome
}

struct ArticleSource(rt_articles::PostgresArticleStore);

#[async_trait]
impl DigestArticles for ArticleSource {
    async fn unemailed(
        &self,
        since: DateTime<Utc>,
        limit: usize,
    ) -> anyhow::Result<Vec<DigestArticle>> {
        let found = self.0.unemailed(since, i64::try_from(limit)?).await?;
        Ok(found
            .into_iter()
            .map(|article| DigestArticle {
                path: format!("/news/{}", rt_articles::slug(&article)),
                id: article.id,
                headline: article.headline,
                dek: article.dek,
            })
            .collect())
    }

    async fn mark_emailed(&self, ids: &[Uuid]) -> anyhow::Result<()> {
        self.0.mark_emailed(ids).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_sent_without_the_send_flag() {
        let args = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        assert!(!parse_send(&args(&[])).unwrap());
        assert!(parse_send(&args(&["--send"])).unwrap());
        assert!(parse_send(&args(&["-send"])).unwrap());
        assert!(parse_send(&args(&["--sned"])).is_err());
    }
}
