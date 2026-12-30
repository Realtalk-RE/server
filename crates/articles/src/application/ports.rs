use async_trait::async_trait;
use rt_uploads::{MirrorError, ObjectError};
use uuid::Uuid;

use crate::domain::{
    Article, ArticleEdit, EditAuthor, FeedItem, Revision, RewrittenArticle, SitemapStory, Status,
};

#[derive(Debug, thiserror::Error)]
#[error("item is not about real estate")]
pub struct NotRealEstate;

#[async_trait]
pub trait ArticleStore: Send + Sync {
    async fn exists(&self, source_url: &str) -> anyhow::Result<bool>;
    async fn insert(&self, article: &Article) -> anyhow::Result<()>;
}

#[async_trait]
pub trait ArticleReader: Send + Sync {
    async fn list_published(&self, limit: i64) -> anyhow::Result<Vec<Article>>;
    async fn get_published(&self, id: Uuid) -> anyhow::Result<Option<Article>>;
    async fn list_for_sitemap(&self, limit: i64) -> anyhow::Result<Vec<SitemapStory>>;
}

#[async_trait]
pub trait EditorialStore: Send + Sync {
    async fn list_by_status(&self, status: Status, limit: i64) -> anyhow::Result<Vec<Article>>;
    async fn get(&self, id: Uuid) -> anyhow::Result<Option<Article>>;
    async fn update_content(
        &self,
        id: Uuid,
        edit: &ArticleEdit,
        author: &EditAuthor,
    ) -> anyhow::Result<Option<Article>>;
    async fn set_status(&self, id: Uuid, status: Status) -> anyhow::Result<bool>;
    async fn list_revisions(&self, article_id: Uuid, limit: i64) -> anyhow::Result<Vec<Revision>>;
    async fn get_revision(
        &self,
        article_id: Uuid,
        revision_id: Uuid,
    ) -> anyhow::Result<Option<Revision>>;
}

#[async_trait]
pub trait FeedFetcher: Send + Sync {
    async fn fetch_items(&self, feed_url: &str) -> anyhow::Result<Vec<FeedItem>>;
}

#[async_trait]
pub trait Rewriter: Send + Sync {
    async fn rewrite(&self, item: &FeedItem) -> anyhow::Result<RewrittenArticle>;
}

#[async_trait]
pub trait PageImageFinder: Send + Sync {
    async fn page_image(&self, page_url: &str) -> anyhow::Result<String>;
}

#[async_trait]
pub trait PictureMirror: Send + Sync {
    async fn mirror(&self, article_id: Uuid, source_url: &str) -> Result<String, MirrorError>;
}

#[async_trait]
pub trait PictureStore: Send + Sync {
    async fn store_upload(&self, article_id: Uuid, body: Vec<u8>) -> Result<String, MirrorError>;
}

#[async_trait]
pub trait ArticleImageReader: Send + Sync {
    async fn get_object(&self, key: &str) -> Result<(Vec<u8>, String), ObjectError>;
}

#[async_trait]
impl PictureMirror for rt_uploads::ImageMirror {
    async fn mirror(&self, article_id: Uuid, source_url: &str) -> Result<String, MirrorError> {
        rt_uploads::ImageMirror::mirror(self, article_id, source_url).await
    }
}

#[async_trait]
impl PictureStore for rt_uploads::ImageMirror {
    async fn store_upload(&self, article_id: Uuid, body: Vec<u8>) -> Result<String, MirrorError> {
        rt_uploads::ImageMirror::store_upload(self, article_id, body).await
    }
}
