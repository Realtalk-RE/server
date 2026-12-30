use anyhow::{Context, anyhow};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::types::Json;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::application::{ArticleReader, ArticleStore, EditorialStore};
use crate::domain::{
    Article, ArticleEdit, EditAuthor, EditChannel, Revision, Section, SitemapStory, Status,
    decode_body,
};

macro_rules! article_columns {
    () => {
        "id, source_url, source_outlet, topic, headline, dek, sentiment, sentiment_label, body, status, published_at"
    };
}

macro_rules! revision_columns {
    () => {
        "id, article_id, topic, headline, dek, body, edited_by, edited_via, created_at"
    };
}

type IdSource = Box<dyn Fn() -> Uuid + Send + Sync>;

pub struct PostgresArticleStore {
    pool: PgPool,
    new_id: IdSource,
}

fn article_from_row(row: &PgRow) -> Result<Article, sqlx::Error> {
    let status: String = row.try_get("status")?;
    let Json(body): Json<Value> = row.try_get("body")?;
    Ok(Article {
        id: row.try_get("id")?,
        source_url: row.try_get("source_url")?,
        source_outlet: row.try_get("source_outlet")?,
        topic: row.try_get("topic")?,
        headline: row.try_get("headline")?,
        dek: row.try_get("dek")?,
        sentiment: row.try_get("sentiment")?,
        sentiment_label: row.try_get("sentiment_label")?,
        body: decode_body(&body),
        status: Status::parse(&status).map_err(|error| sqlx::Error::Decode(Box::new(error)))?,
        published_at: row.try_get("published_at")?,
    })
}

fn revision_from_row(row: &PgRow) -> Result<Revision, sqlx::Error> {
    let via: String = row.try_get("edited_via")?;
    let Json(body): Json<Value> = row.try_get("body")?;
    Ok(Revision {
        id: row.try_get("id")?,
        article_id: row.try_get("article_id")?,
        content: ArticleEdit {
            topic: row.try_get("topic")?,
            headline: row.try_get("headline")?,
            dek: row.try_get("dek")?,
            body: decode_body(&body),
        },
        edited_by: row.try_get("edited_by")?,
        edited_via: if via == EditChannel::Claude.as_str() {
            EditChannel::Claude
        } else {
            EditChannel::Site
        },
        saved_at: row.try_get("created_at")?,
    })
}

fn body_json(sections: &[Section]) -> Json<&[Section]> {
    Json(sections)
}

impl PostgresArticleStore {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            new_id: Box::new(Uuid::new_v4),
        }
    }

    pub async fn unemailed(
        &self,
        since: DateTime<Utc>,
        limit: i64,
    ) -> anyhow::Result<Vec<Article>> {
        let rows = sqlx::query(
            "SELECT id, headline, dek, published_at
		 FROM app.articles
		 WHERE status = $1 AND emailed_at IS NULL AND published_at >= $2
		 ORDER BY published_at ASC
		 LIMIT $3",
        )
        .bind(Status::Published.as_str())
        .bind(since)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .context("list unemailed articles")?;
        rows.iter()
            .map(|row| {
                Ok(Article {
                    id: row.try_get("id")?,
                    headline: row.try_get("headline")?,
                    dek: row.try_get("dek")?,
                    published_at: row.try_get("published_at")?,
                    status: Status::Published,
                    ..Article::default()
                })
            })
            .collect::<Result<_, sqlx::Error>>()
            .context("scan unemailed article")
    }

    pub async fn mark_emailed(&self, ids: &[Uuid]) -> anyhow::Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        sqlx::query("UPDATE app.articles SET emailed_at = now() WHERE id = ANY($1)")
            .bind(ids)
            .execute(&self.pool)
            .await
            .context("mark articles emailed")?;
        Ok(())
    }

    async fn list(&self, status: Status, limit: i64, action: &str) -> anyhow::Result<Vec<Article>> {
        let rows = sqlx::query(concat!(
            "SELECT ",
            article_columns!(),
            "
		 FROM app.articles
		 WHERE status = $1
		 ORDER BY published_at DESC
		 LIMIT $2"
        ))
        .bind(status.as_str())
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| anyhow!("{action}: {error}"))?;
        rows.iter()
            .map(article_from_row)
            .collect::<Result<_, _>>()
            .context("scan article")
    }
}

#[async_trait]
impl ArticleStore for PostgresArticleStore {
    async fn exists(&self, source_url: &str) -> anyhow::Result<bool> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM app.articles WHERE source_url = $1)")
            .bind(source_url)
            .fetch_one(&self.pool)
            .await
            .context("check article exists")
    }

    async fn insert(&self, article: &Article) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO app.articles
			(id, source_url, source_outlet, topic, headline, dek, sentiment, sentiment_label, body, status, published_at)
		 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
		 ON CONFLICT (source_url) DO NOTHING",
        )
        .bind(article.id)
        .bind(&article.source_url)
        .bind(&article.source_outlet)
        .bind(&article.topic)
        .bind(&article.headline)
        .bind(&article.dek)
        .bind(&article.sentiment)
        .bind(&article.sentiment_label)
        .bind(body_json(&article.body))
        .bind(article.status.as_str())
        .bind(article.published_at)
        .execute(&self.pool)
        .await
        .context("insert article")?;
        Ok(())
    }
}

#[async_trait]
impl ArticleReader for PostgresArticleStore {
    async fn list_published(&self, limit: i64) -> anyhow::Result<Vec<Article>> {
        self.list(Status::Published, limit, "list published articles")
            .await
    }

    async fn get_published(&self, id: Uuid) -> anyhow::Result<Option<Article>> {
        let row = sqlx::query(concat!(
            "SELECT ",
            article_columns!(),
            "
		 FROM app.articles
		 WHERE id = $1 AND status = $2"
        ))
        .bind(id)
        .bind(Status::Published.as_str())
        .fetch_optional(&self.pool)
        .await
        .context("get published article")?;
        row.as_ref()
            .map(article_from_row)
            .transpose()
            .context("get published article")
    }

    async fn list_for_sitemap(&self, limit: i64) -> anyhow::Result<Vec<SitemapStory>> {
        let rows = sqlx::query(
            "SELECT a.id, a.headline,
		        GREATEST(a.published_at,
		                 (SELECT max(r.created_at) FROM app.article_revisions r WHERE r.article_id = a.id)
		        ) AS updated_at
		 FROM app.articles a
		 WHERE a.status = $1
		 ORDER BY a.published_at DESC
		 LIMIT $2",
        )
        .bind(Status::Published.as_str())
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .context("list articles for the sitemap")?;
        rows.iter()
            .map(|row| {
                Ok(SitemapStory {
                    id: row.try_get("id")?,
                    headline: row.try_get("headline")?,
                    updated_at: row.try_get("updated_at")?,
                })
            })
            .collect::<Result<_, sqlx::Error>>()
            .context("scan sitemap article")
    }
}

#[async_trait]
impl EditorialStore for PostgresArticleStore {
    async fn list_by_status(&self, status: Status, limit: i64) -> anyhow::Result<Vec<Article>> {
        self.list(status, limit, "list articles by status").await
    }

    async fn get(&self, id: Uuid) -> anyhow::Result<Option<Article>> {
        let row = sqlx::query(concat!(
            "SELECT ",
            article_columns!(),
            " FROM app.articles WHERE id = $1"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .context("get article")?;
        row.as_ref()
            .map(article_from_row)
            .transpose()
            .context("get article")
    }

    async fn update_content(
        &self,
        id: Uuid,
        edit: &ArticleEdit,
        author: &EditAuthor,
    ) -> anyhow::Result<Option<Article>> {
        let mut transaction = self.pool.begin().await.context("begin article edit")?;
        let saved = sqlx::query(
            "INSERT INTO app.article_revisions (id, article_id, topic, headline, dek, body, edited_by, edited_via)
		 SELECT $2, id, topic, headline, dek, body, $3, $4
		 FROM app.articles
		 WHERE id = $1",
        )
        .bind(id)
        .bind((self.new_id)())
        .bind(&author.clerk_user_id)
        .bind(author.via.as_str())
        .execute(&mut *transaction)
        .await
        .context("save article revision")?;
        if saved.rows_affected() == 0 {
            return Ok(None);
        }
        let row = sqlx::query(concat!(
            "UPDATE app.articles
		 SET topic = $2, headline = $3, dek = $4, body = $5
		 WHERE id = $1
		 RETURNING ",
            article_columns!()
        ))
        .bind(id)
        .bind(&edit.topic)
        .bind(&edit.headline)
        .bind(&edit.dek)
        .bind(body_json(&edit.body))
        .fetch_one(&mut *transaction)
        .await
        .context("update article content")?;
        let article = article_from_row(&row).context("update article content")?;
        transaction.commit().await.context("commit article edit")?;
        Ok(Some(article))
    }

    async fn set_status(&self, id: Uuid, status: Status) -> anyhow::Result<bool> {
        let result = sqlx::query("UPDATE app.articles SET status = $2 WHERE id = $1")
            .bind(id)
            .bind(status.as_str())
            .execute(&self.pool)
            .await
            .context("set article status")?;
        Ok(result.rows_affected() == 1)
    }

    async fn list_revisions(&self, article_id: Uuid, limit: i64) -> anyhow::Result<Vec<Revision>> {
        let rows = sqlx::query(concat!(
            "SELECT ",
            revision_columns!(),
            "
		 FROM app.article_revisions
		 WHERE article_id = $1
		 ORDER BY created_at DESC
		 LIMIT $2"
        ))
        .bind(article_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .context("list article revisions")?;
        rows.iter()
            .map(revision_from_row)
            .collect::<Result<_, _>>()
            .context("scan article revision")
    }

    async fn get_revision(
        &self,
        article_id: Uuid,
        revision_id: Uuid,
    ) -> anyhow::Result<Option<Revision>> {
        let row = sqlx::query(concat!(
            "SELECT ",
            revision_columns!(),
            " FROM app.article_revisions WHERE id = $1 AND article_id = $2"
        ))
        .bind(revision_id)
        .bind(article_id)
        .fetch_optional(&self.pool)
        .await
        .context("get article revision")?;
        row.as_ref()
            .map(revision_from_row)
            .transpose()
            .context("get article revision")
    }
}
