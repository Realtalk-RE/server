use async_trait::async_trait;
use rt_articles::{
    Article, ArticleEdit, EditAuthor, EditorialError, EditorialService, Revision, Status,
};
use rt_auth::{OAuthError, OAuthIdentity};
use uuid::Uuid;

#[async_trait]
pub trait Editorial: Send + Sync {
    async fn list(&self, status: Status, limit: i64) -> Result<Vec<Article>, EditorialError>;
    async fn get(&self, id: Uuid) -> Result<Article, EditorialError>;
    async fn edit(
        &self,
        id: Uuid,
        edit: &ArticleEdit,
        author: &EditAuthor,
    ) -> Result<Article, EditorialError>;
    async fn set_status(&self, id: Uuid, status: Status) -> Result<(), EditorialError>;
    async fn revisions(
        &self,
        article_id: Uuid,
        limit: i64,
    ) -> Result<Vec<Revision>, EditorialError>;
    async fn restore(
        &self,
        article_id: Uuid,
        revision_id: Uuid,
        author: &EditAuthor,
    ) -> Result<Article, EditorialError>;
}

#[async_trait]
impl Editorial for EditorialService {
    async fn list(&self, status: Status, limit: i64) -> Result<Vec<Article>, EditorialError> {
        EditorialService::list(self, status, limit).await
    }

    async fn get(&self, id: Uuid) -> Result<Article, EditorialError> {
        EditorialService::get(self, id).await
    }

    async fn edit(
        &self,
        id: Uuid,
        edit: &ArticleEdit,
        author: &EditAuthor,
    ) -> Result<Article, EditorialError> {
        EditorialService::edit(self, id, edit, author).await
    }

    async fn set_status(&self, id: Uuid, status: Status) -> Result<(), EditorialError> {
        EditorialService::set_status(self, id, status).await
    }

    async fn revisions(
        &self,
        article_id: Uuid,
        limit: i64,
    ) -> Result<Vec<Revision>, EditorialError> {
        EditorialService::revisions(self, article_id, limit).await
    }

    async fn restore(
        &self,
        article_id: Uuid,
        revision_id: Uuid,
        author: &EditAuthor,
    ) -> Result<Article, EditorialError> {
        EditorialService::restore(self, article_id, revision_id, author).await
    }
}

#[async_trait]
pub trait AccessTokenVerifier: Send + Sync {
    async fn verify_access_token(&self, access_token: &str) -> Result<OAuthIdentity, OAuthError>;
}
