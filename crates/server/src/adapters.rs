use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use rt_articles::{EditorCheck, Editors};
use rt_core::accounts::Viewer;
use rt_creators::Entry;
use rt_uploads::{ImageMirror, MirrorError};

pub struct SharedEditors(pub Arc<Editors>);

#[async_trait]
impl rt_ads::ReviewerCheck for SharedEditors {
    async fn allowed(&self, viewer: &Viewer) -> bool {
        EditorCheck::allowed(self.0.as_ref(), viewer).await
    }
}

#[async_trait]
impl rt_metering::EditorCheck for SharedEditors {
    async fn allowed(&self, viewer: &Viewer) -> bool {
        EditorCheck::allowed(self.0.as_ref(), viewer).await
    }
}

#[async_trait]
impl rt_traffic::Admins for SharedEditors {
    async fn allowed(&self, viewer: &Viewer) -> bool {
        EditorCheck::allowed(self.0.as_ref(), viewer).await
    }
}

pub struct ListingPhotoMirror(pub ImageMirror);

#[async_trait]
impl rt_listings::PhotoMirror for ListingPhotoMirror {
    async fn mirror_listing_photo(&self, source_url: &str) -> anyhow::Result<String> {
        Ok(self.0.mirror_listing_photo(source_url).await?)
    }

    async fn store_listing_photo(
        &self,
        body: Vec<u8>,
    ) -> Result<String, rt_listings::ListingError> {
        self.0
            .store_listing_photo(body)
            .await
            .map_err(|error| match error {
                MirrorError::Rejected(rejected) => {
                    rt_listings::ListingError::Invalid(rejected.reason)
                }
                MirrorError::Failed(error) => rt_listings::ListingError::Other(error),
            })
    }
}

pub struct BlogFeeds(pub rt_articles::RssAtomFetcher);

#[async_trait]
impl rt_creators::FeedReader for BlogFeeds {
    async fn read(&self, feed_url: &str) -> anyhow::Result<Vec<Entry>> {
        let started = Utc::now();
        let items = rt_articles::FeedFetcher::fetch_items(&self.0, feed_url).await?;
        Ok(items
            .into_iter()
            .filter_map(|item| {
                let published_at = item.published_at.filter(|at| *at < started)?;
                Some(Entry {
                    id: item.source_url.clone(),
                    title: item.title,
                    text: item.summary,
                    url: item.source_url,
                    image_url: item.image_url,
                    published_at,
                })
            })
            .collect())
    }
}

pub struct PodcastFeeds(pub rt_podcasts::RssReader);

#[async_trait]
impl rt_creators::FeedReader for PodcastFeeds {
    async fn read(&self, feed_url: &str) -> anyhow::Result<Vec<Entry>> {
        let show = rt_podcasts::Show {
            feed_url: feed_url.to_string(),
            ..rt_podcasts::Show::default()
        };
        let episodes = rt_podcasts::FeedReader::episodes(&self.0, &show).await?;
        Ok(episodes
            .into_iter()
            .filter_map(|episode| {
                Some(Entry {
                    published_at: episode.published_at?,
                    id: episode.id,
                    title: episode.title,
                    text: episode.summary,
                    url: episode.link,
                    image_url: episode.thumbnail,
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::routing::get;
    use rt_creators::FeedReader;

    use super::*;

    const FEED: &str = r#"<rss version="2.0"><channel><title>Show</title>
        <item><title>Dated</title><guid>g1</guid><link>https://blog.test/1</link>
          <pubDate>Sun, 20 Dec 2026 10:00:00 +0000</pubDate>
          <enclosure url="https://cdn.test/1.mp3" type="audio/mpeg"/></item>
        <item><title>Undated</title><guid>g2</guid><link>https://blog.test/2</link>
          <enclosure url="https://cdn.test/2.mp3" type="audio/mpeg"/></item>
        </channel></rss>"#;

    #[tokio::test]
    async fn undated_items_are_left_out_of_creator_feeds() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/feed", listener.local_addr().unwrap());
        let router = Router::new().route("/feed", get(|| async { FEED }));
        tokio::spawn(async move { axum::serve(listener, router).await });

        let blog = BlogFeeds(rt_articles::RssAtomFetcher::new().unwrap());
        let posts = blog.read(&url).await.unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].id, "https://blog.test/1");

        let podcast = PodcastFeeds(rt_podcasts::RssReader::new());
        let episodes = podcast.read(&url).await.unwrap();
        assert_eq!(episodes.len(), 1);
        assert_eq!(episodes[0].id, "g1");
        assert_eq!(episodes[0].url, "https://blog.test/1");
    }
}
