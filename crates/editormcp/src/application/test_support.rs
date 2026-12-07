use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use rt_articles::{
    Article, ArticleEdit, Block, EditAuthor, EditorialError, Revision, Section, Status, clean_edit,
};
use uuid::Uuid;

use super::Editorial;

pub struct FakeEditorial {
    pub article: Mutex<Article>,
    pub authors: Mutex<Vec<EditAuthor>>,
}

impl FakeEditorial {
    pub fn holding(article: Article) -> Self {
        Self {
            article: Mutex::new(article),
            authors: Mutex::new(Vec::new()),
        }
    }

    pub fn article(&self) -> Article {
        self.article.lock().unwrap().clone()
    }
}

pub fn stack(parts: Vec<Block>) -> Vec<Section> {
    vec![Section {
        layout: "stack".to_string(),
        parts,
    }]
}

pub fn paragraph(text: &str) -> Block {
    Block {
        text: text.to_string(),
        ..Default::default()
    }
}

pub fn sample_article() -> Article {
    Article {
        id: Uuid::new_v4(),
        source_url: "https://source.example.com/story".to_string(),
        source_outlet: String::new(),
        topic: "Local".to_string(),
        headline: "Old headline".to_string(),
        dek: "Old dek".to_string(),
        sentiment: Default::default(),
        sentiment_label: String::new(),
        body: stack(vec![paragraph("First paragraph.")]),
        status: Status::Published,
        published_at: Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap(),
    }
}

#[async_trait]
impl Editorial for FakeEditorial {
    async fn list(&self, _: Status, _: i64) -> Result<Vec<Article>, EditorialError> {
        Ok(vec![self.article()])
    }

    async fn get(&self, id: Uuid) -> Result<Article, EditorialError> {
        let article = self.article();
        if article.id == id {
            Ok(article)
        } else {
            Err(EditorialError::ArticleNotFound)
        }
    }

    async fn edit(
        &self,
        id: Uuid,
        edit: &ArticleEdit,
        author: &EditAuthor,
    ) -> Result<Article, EditorialError> {
        let mut article = self.article.lock().unwrap();
        if article.id != id {
            return Err(EditorialError::ArticleNotFound);
        }
        let clean = clean_edit(edit)?;
        self.authors.lock().unwrap().push(author.clone());
        article.topic = clean.topic;
        article.headline = clean.headline;
        article.dek = clean.dek;
        article.body = clean.body;
        Ok(article.clone())
    }

    async fn set_status(&self, _: Uuid, _: Status) -> Result<(), EditorialError> {
        Ok(())
    }

    async fn revisions(&self, _: Uuid, _: i64) -> Result<Vec<Revision>, EditorialError> {
        Ok(Vec::new())
    }

    async fn restore(&self, _: Uuid, _: Uuid, _: &EditAuthor) -> Result<Article, EditorialError> {
        Err(EditorialError::Store(anyhow::anyhow!("database exploded")))
    }
}
