use std::collections::HashSet;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rt_articles::{
    Article, ArticleEdit, Block, EditAuthor, Image, PictureMirror, Section, Status, TOPICS, slug,
};
use rt_uploads::MirrorError;
use serde::Serialize;
use uuid::Uuid;

use super::Editorial;
use crate::domain::{ToolError, WRITING_GUIDE, live_note, parse_article_ref, status_note};

#[derive(Debug, Serialize)]
pub struct ArticleView {
    id: String,
    slug: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    url: String,
    status: &'static str,
    topic: String,
    headline: String,
    dek: String,
    body: Vec<Section>,
    source_url: String,
    source_outlet: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    sentiment_label: String,
    published_at: String,
}

#[derive(Debug, Serialize)]
pub struct ArticleSummary {
    id: String,
    slug: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    url: String,
    status: &'static str,
    topic: String,
    headline: String,
    published_at: String,
}

#[derive(Debug, Serialize)]
pub struct RevisionView {
    id: String,
    headline: String,
    edited_via: &'static str,
    edited_by: String,
    saved_at: String,
}

#[derive(Debug, Serialize)]
pub struct WritingGuide {
    guide: &'static str,
    topics: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct ArticleList {
    articles: Vec<ArticleSummary>,
}

#[derive(Debug, Serialize)]
pub struct ArticleOutput {
    pub article: ArticleView,
    #[serde(skip_serializing_if = "str::is_empty")]
    note: &'static str,
}

#[derive(Debug, Serialize)]
pub struct StatusOutput {
    id: String,
    status: &'static str,
    note: &'static str,
}

#[derive(Debug, Serialize)]
pub struct RevisionList {
    revisions: Vec<RevisionView>,
}

#[derive(Debug, Clone, Default)]
pub struct ArticleUpdate {
    pub article: String,
    pub topic: Option<String>,
    pub headline: Option<String>,
    pub dek: Option<String>,
    pub body: Option<Vec<Section>>,
}

fn timestamp(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn merge_edit(current: &Article, update: ArticleUpdate) -> ArticleEdit {
    ArticleEdit {
        topic: update.topic.unwrap_or_else(|| current.topic.clone()),
        headline: update.headline.unwrap_or_else(|| current.headline.clone()),
        dek: update.dek.unwrap_or_else(|| current.dek.clone()),
        body: update.body.unwrap_or_else(|| current.body.clone()),
    }
}

fn picture_links(sections: &[Section]) -> HashSet<&str> {
    sections
        .iter()
        .flat_map(|section| &section.parts)
        .filter_map(|part| part.image.as_ref())
        .map(|image| image.url.as_str())
        .collect()
}

pub struct ArticleToolsService {
    editorial: Arc<dyn Editorial>,
    site_url: String,
    pictures: Option<Arc<dyn PictureMirror>>,
}

impl ArticleToolsService {
    pub fn new(editorial: Arc<dyn Editorial>, site_url: &str) -> Self {
        Self {
            editorial,
            site_url: site_url.trim_end_matches('/').to_string(),
            pictures: None,
        }
    }

    pub fn with_pictures(mut self, pictures: Arc<dyn PictureMirror>) -> Self {
        self.pictures = Some(pictures);
        self
    }

    fn article_url(&self, article: &Article) -> String {
        if self.site_url.is_empty() {
            return String::new();
        }
        format!("{}/news/{}", self.site_url, slug(article))
    }

    fn view(&self, article: Article) -> ArticleView {
        ArticleView {
            id: article.id.to_string(),
            slug: slug(&article),
            url: self.article_url(&article),
            status: article.status.as_str(),
            published_at: timestamp(article.published_at),
            topic: article.topic,
            headline: article.headline,
            dek: article.dek,
            body: article.body,
            source_url: article.source_url,
            source_outlet: article.source_outlet,
            sentiment_label: article.sentiment_label,
        }
    }

    fn summary(&self, article: Article) -> ArticleSummary {
        ArticleSummary {
            id: article.id.to_string(),
            slug: slug(&article),
            url: self.article_url(&article),
            status: article.status.as_str(),
            published_at: timestamp(article.published_at),
            topic: article.topic,
            headline: article.headline,
        }
    }

    fn saved(&self, article: Article) -> ArticleOutput {
        let note = live_note(article.status);
        ArticleOutput {
            article: self.view(article),
            note,
        }
    }

    pub fn guide(&self) -> WritingGuide {
        let mut topics = TOPICS.to_vec();
        topics.sort_unstable();
        WritingGuide {
            guide: WRITING_GUIDE,
            topics,
        }
    }

    pub async fn list(&self, status: &str, limit: i64) -> Result<ArticleList, ToolError> {
        let status = match status.trim() {
            "" => Status::Published,
            value => Status::parse(value).map_err(|_| ToolError::InvalidStatus)?,
        };
        let found = self.editorial.list(status, limit).await?;
        Ok(ArticleList {
            articles: found
                .into_iter()
                .map(|article| self.summary(article))
                .collect(),
        })
    }

    pub async fn get(&self, reference: &str) -> Result<ArticleOutput, ToolError> {
        let id = parse_article_ref(reference)?;
        let article = self.editorial.get(id).await?;
        Ok(ArticleOutput {
            article: self.view(article),
            note: "",
        })
    }

    pub async fn update(
        &self,
        update: ArticleUpdate,
        author: &EditAuthor,
    ) -> Result<ArticleOutput, ToolError> {
        let id = parse_article_ref(&update.article)?;
        let current = self.editorial.get(id).await?;
        let mut edit = merge_edit(&current, update);
        let kept = picture_links(&current.body);
        for part in edit.body.iter_mut().flat_map(|section| &mut section.parts) {
            self.store_picture(id, part, &kept).await?;
        }
        let saved = self.editorial.edit(id, &edit, author).await?;
        Ok(self.saved(saved))
    }

    async fn store_picture(
        &self,
        id: Uuid,
        part: &mut Block,
        kept: &HashSet<&str>,
    ) -> Result<(), ToolError> {
        let Some(Image { url, .. }) = &mut part.image else {
            return Ok(());
        };
        if kept.contains(url.as_str()) {
            return Ok(());
        }
        let not_copied = |url: &str, reason: &str| ToolError::PictureNotCopied {
            url: url.to_string(),
            reason: reason.to_string(),
        };
        let Some(pictures) = &self.pictures else {
            return Err(not_copied(
                url,
                "picture storage isn't set up on this server",
            ));
        };
        match pictures.mirror(id, url).await {
            Ok(link) => {
                *url = link;
                Ok(())
            }
            Err(MirrorError::Rejected(rejected)) => Err(not_copied(url, &rejected.reason)),
            Err(MirrorError::Failed(_)) => {
                Err(not_copied(url, "storage failed, so try again in a moment"))
            }
        }
    }

    pub async fn set_status(
        &self,
        reference: &str,
        status: &str,
    ) -> Result<StatusOutput, ToolError> {
        let id = parse_article_ref(reference)?;
        let status = Status::parse(status.trim()).map_err(|_| ToolError::InvalidStatus)?;
        self.editorial.set_status(id, status).await?;
        Ok(StatusOutput {
            id: id.to_string(),
            status: status.as_str(),
            note: status_note(status),
        })
    }

    pub async fn revisions(&self, reference: &str, limit: i64) -> Result<RevisionList, ToolError> {
        let id = parse_article_ref(reference)?;
        self.editorial.get(id).await?;
        let found = self.editorial.revisions(id, limit).await?;
        Ok(RevisionList {
            revisions: found
                .into_iter()
                .map(|revision| RevisionView {
                    id: revision.id.to_string(),
                    headline: revision.content.headline,
                    edited_via: revision.edited_via.as_str(),
                    edited_by: revision.edited_by,
                    saved_at: timestamp(revision.saved_at),
                })
                .collect(),
        })
    }

    pub async fn restore(
        &self,
        reference: &str,
        revision_id: &str,
        author: &EditAuthor,
    ) -> Result<ArticleOutput, ToolError> {
        let id = parse_article_ref(reference)?;
        let revision_id =
            Uuid::parse_str(revision_id.trim()).map_err(|_| ToolError::BadRevisionRef)?;
        let saved = self.editorial.restore(id, revision_id, author).await?;
        Ok(self.saved(saved))
    }
}

#[cfg(test)]
mod tests;
