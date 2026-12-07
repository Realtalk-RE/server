use std::sync::Arc;

use uuid::Uuid;

use super::EditorialStore;
use crate::domain::{
    Article, ArticleEdit, DEFAULT_EDITORIAL_LIST_LIMIT, DEFAULT_REVISION_LIST_LIMIT, EditAuthor,
    EditorialError, MAX_EDITORIAL_LIST_LIMIT, MAX_REVISION_LIST_LIMIT, Revision, Status,
    clean_edit,
};

fn clamp_limit(requested: i64, fallback: i64, ceiling: i64) -> i64 {
    if requested <= 0 {
        fallback
    } else {
        requested.min(ceiling)
    }
}

#[derive(Clone)]
pub struct EditorialService {
    store: Arc<dyn EditorialStore>,
}

impl EditorialService {
    pub fn new(store: Arc<dyn EditorialStore>) -> Self {
        Self { store }
    }

    pub async fn list(&self, status: Status, limit: i64) -> Result<Vec<Article>, EditorialError> {
        let limit = clamp_limit(
            limit,
            DEFAULT_EDITORIAL_LIST_LIMIT,
            MAX_EDITORIAL_LIST_LIMIT,
        );
        Ok(self.store.list_by_status(status, limit).await?)
    }

    pub async fn get(&self, id: Uuid) -> Result<Article, EditorialError> {
        self.store
            .get(id)
            .await?
            .ok_or(EditorialError::ArticleNotFound)
    }

    pub async fn edit(
        &self,
        id: Uuid,
        edit: &ArticleEdit,
        author: &EditAuthor,
    ) -> Result<Article, EditorialError> {
        let clean = clean_edit(edit)?;
        self.store
            .update_content(id, &clean, author)
            .await?
            .ok_or(EditorialError::ArticleNotFound)
    }

    pub async fn set_status(&self, id: Uuid, status: Status) -> Result<(), EditorialError> {
        if self.store.set_status(id, status).await? {
            Ok(())
        } else {
            Err(EditorialError::ArticleNotFound)
        }
    }

    pub async fn revisions(
        &self,
        article_id: Uuid,
        limit: i64,
    ) -> Result<Vec<Revision>, EditorialError> {
        let limit = clamp_limit(limit, DEFAULT_REVISION_LIST_LIMIT, MAX_REVISION_LIST_LIMIT);
        Ok(self.store.list_revisions(article_id, limit).await?)
    }

    pub async fn restore(
        &self,
        article_id: Uuid,
        revision_id: Uuid,
        author: &EditAuthor,
    ) -> Result<Article, EditorialError> {
        let revision = self
            .store
            .get_revision(article_id, revision_id)
            .await?
            .ok_or(EditorialError::RevisionNotFound)?;
        self.edit(article_id, &revision.content, author).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;
    use crate::domain::{Block, Section};

    #[derive(Default)]
    struct Store {
        saved: Mutex<Vec<ArticleEdit>>,
        limits: Mutex<Vec<i64>>,
        revision: Option<Revision>,
    }

    #[async_trait]
    impl EditorialStore for Store {
        async fn list_by_status(&self, _: Status, limit: i64) -> anyhow::Result<Vec<Article>> {
            self.limits.lock().unwrap().push(limit);
            Ok(Vec::new())
        }

        async fn get(&self, _: Uuid) -> anyhow::Result<Option<Article>> {
            Ok(None)
        }

        async fn update_content(
            &self,
            id: Uuid,
            edit: &ArticleEdit,
            _: &EditAuthor,
        ) -> anyhow::Result<Option<Article>> {
            self.saved.lock().unwrap().push(edit.clone());
            Ok(Some(Article {
                id,
                headline: edit.headline.clone(),
                ..Article::default()
            }))
        }

        async fn set_status(&self, _: Uuid, _: Status) -> anyhow::Result<bool> {
            Ok(false)
        }

        async fn list_revisions(&self, _: Uuid, limit: i64) -> anyhow::Result<Vec<Revision>> {
            self.limits.lock().unwrap().push(limit);
            Ok(Vec::new())
        }

        async fn get_revision(&self, _: Uuid, _: Uuid) -> anyhow::Result<Option<Revision>> {
            Ok(self.revision.clone())
        }
    }

    #[tokio::test]
    async fn limits_are_defaulted_and_capped() {
        let store = Arc::new(Store::default());
        let service = EditorialService::new(store.clone());
        for limit in [0, 7, 1000] {
            service.list(Status::Published, limit).await.unwrap();
        }
        for limit in [-1, 1000] {
            service.revisions(Uuid::new_v4(), limit).await.unwrap();
        }
        assert_eq!(*store.limits.lock().unwrap(), [30, 7, 100, 20, 50]);
    }

    #[tokio::test]
    async fn missing_rows_are_named() {
        let service = EditorialService::new(Arc::new(Store::default()));
        let id = Uuid::new_v4();
        assert!(matches!(
            service.get(id).await,
            Err(EditorialError::ArticleNotFound)
        ));
        assert!(matches!(
            service.set_status(id, Status::Rejected).await,
            Err(EditorialError::ArticleNotFound)
        ));
        assert!(matches!(
            service.restore(id, id, &EditAuthor::default()).await,
            Err(EditorialError::RevisionNotFound)
        ));
    }

    #[tokio::test]
    async fn restoring_saves_the_cleaned_old_words() {
        let revision = Revision {
            content: ArticleEdit {
                topic: "Rates".to_string(),
                headline: "  Old   headline ".to_string(),
                dek: "Old dek".to_string(),
                body: vec![Section {
                    layout: String::new(),
                    parts: vec![Block::text("Old words")],
                }],
            },
            ..Revision::default()
        };
        let store = Arc::new(Store {
            revision: Some(revision),
            ..Store::default()
        });
        let service = EditorialService::new(store.clone());
        let article = service
            .restore(Uuid::new_v4(), Uuid::new_v4(), &EditAuthor::default())
            .await
            .unwrap();
        assert_eq!(article.headline, "Old headline");
        assert_eq!(store.saved.lock().unwrap()[0].body[0].layout, "stack");
    }
}
