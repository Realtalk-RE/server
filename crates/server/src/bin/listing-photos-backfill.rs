use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use rt_core::db;
use rt_listings::{HotlinkedPhoto, PostgresPhotoBackfillStore};
use rt_uploads::ImageMirror;

const RUN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[tokio::main]
async fn main() {
    rt_core::logging::configure();
    let result = match parse_apply(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(apply) => tokio::time::timeout(RUN_TIMEOUT, run(apply))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("listing photo backfill timed out"))),
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        tracing::error!(
            error = format!("{error:#}"),
            "Listing photo backfill failed"
        );
        std::process::exit(1);
    }
}

fn parse_apply(args: &[String]) -> anyhow::Result<bool> {
    let mut apply = false;
    for arg in args {
        match arg.as_str() {
            "-apply" | "--apply" | "-apply=true" | "--apply=true" => apply = true,
            "-apply=false" | "--apply=false" => apply = false,
            other => bail!("unknown argument {other:?}; the only flag is --apply"),
        }
    }
    Ok(apply)
}

async fn run(apply: bool) -> anyhow::Result<()> {
    let database = db::Config::from_env().context("database config")?;
    let pool = db::open(&database).await.context("database connection")?;
    let store = PostgresPhotoBackfillStore::new(pool.clone());

    let pending = store.hotlinked(rt_uploads::ARTICLE_IMAGE_ROUTE).await?;
    tracing::info!(
        count = pending.len(),
        apply,
        "Listings with hotlinked photos"
    );
    if !apply {
        for photo in &pending {
            println!("{}  {}", photo.id, photo.image_url);
        }
        return Ok(());
    }
    let objects = rt_uploads::S3Store::from_env().context("picture storage")?;
    let mirror = ImageMirror::new(
        Arc::new(objects),
        Arc::new(rt_uploads::HttpPictureDownloader::new()?),
    );
    compress_all(&store, &mirror, &pending).await;
    pool.close().await;
    Ok(())
}

async fn compress_all(
    store: &PostgresPhotoBackfillStore,
    mirror: &ImageMirror,
    pending: &[HotlinkedPhoto],
) {
    let (mut updated, mut failed) = (0, 0);
    for photo in pending {
        let stored = match mirror.mirror_listing_photo(&photo.image_url).await {
            Ok(stored) => stored,
            Err(error) => {
                failed += 1;
                tracing::warn!(listing = %photo.id, %error, "Photo left as is");
                continue;
            }
        };
        match store.save_image_url(photo.id, &stored).await {
            Ok(()) => updated += 1,
            Err(error) => {
                failed += 1;
                tracing::warn!(listing = %photo.id, %error, "Photo link not saved");
            }
        }
    }
    tracing::info!(updated, failed, "Listing photo backfill done");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_changes_without_the_apply_flag() {
        assert!(!parse_apply(&[]).unwrap());
        assert!(parse_apply(&["--apply".to_string()]).unwrap());
        assert!(parse_apply(&["--aply".to_string()]).is_err());
    }
}
