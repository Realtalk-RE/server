use std::sync::{Arc, LazyLock};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, RawQuery, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use chrono::{DateTime, Utc};
use multer::{Constraints, Multipart, SizeLimit};
use regex::Regex;
use rt_core::accounts::Viewer;
use rt_core::web;
use rt_uploads::{ARTICLE_IMAGE_ROUTE, MAX_MIRRORED_IMAGE_BYTES, MirrorError, ObjectError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::application::{
    ArticleImageReader, ArticleReader, EditorCheck, EditorialStore, PictureStore,
};
use crate::domain::{
    Article, ArticleEdit, Block, EditAuthor, EditChannel, EditorialError, Image, Section, Status,
    clean_edit, id_from_slug, query_value, read_minutes, relative_time, slug, slug_of,
};

const DEFAULT_LIST_LIMIT: i64 = 30;
const REVIEW_LIST_LIMIT: i64 = 100;
const SITEMAP_LIMIT: i64 = 10_000;
const MAX_REVIEW_BYTES: usize = 1 << 10;
const MAX_EDIT_BYTES: usize = 1 << 20;
const MAX_PICTURE_REQUEST_BYTES: u64 = MAX_MIRRORED_IMAGE_BYTES as u64 + (1 << 20);
const PICTURE_FIELD_NAME: &str = "image";
const BYLINE: &str = "RealTalk Staff";
const PICTURE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

static PICTURE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9a-f-]{36}/[0-9a-f]{16}\.(jpg|png|webp)$").expect("picture key pattern")
});

pub struct HttpHandler {
    articles: Arc<dyn ArticleReader>,
    review: Option<(Arc<dyn EditorialStore>, Arc<dyn EditorCheck>)>,
    pictures: Option<Arc<dyn PictureStore>>,
    images: Option<Arc<dyn ArticleImageReader>>,
}

impl HttpHandler {
    pub fn new(articles: Arc<dyn ArticleReader>) -> Self {
        Self {
            articles,
            review: None,
            pictures: None,
            images: None,
        }
    }

    pub fn enable_review(
        &mut self,
        review: Arc<dyn EditorialStore>,
        editors: Arc<dyn EditorCheck>,
    ) {
        self.review = Some((review, editors));
    }

    pub fn enable_pictures(&mut self, pictures: Arc<dyn PictureStore>) {
        self.pictures = Some(pictures);
    }

    pub fn enable_article_images(&mut self, images: Arc<dyn ArticleImageReader>) {
        self.images = Some(images);
    }

    async fn reviewer(&self, viewer: &Viewer) -> Option<&Arc<dyn EditorialStore>> {
        let (review, editors) = self.review.as_ref()?;
        editors.allowed(viewer).await.then_some(review)
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    let picture_root = format!("{ARTICLE_IMAGE_ROUTE}/");
    let picture_path = format!("{ARTICLE_IMAGE_ROUTE}/{{*path}}");
    Router::new()
        .route("/api/v1/articles", get(articles))
        .route("/api/v1/sitemap/articles", get(sitemap))
        .route("/api/v1/articles/{slug}", get(article))
        .route(&picture_root, get(missing_picture))
        .route(&picture_path, get(article_picture))
        .with_state(handler)
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/review/articles", get(review_queue))
        .route("/api/v1/review/articles/{id}", patch(review))
        .route("/api/v1/review/me", get(editor))
        .route("/api/v1/review/articles/{id}/content", put(edit))
        .route("/api/v1/review/articles/images", post(picture_upload))
        .with_state(handler)
}

#[derive(Serialize)]
struct ArticleView {
    id: String,
    slug: String,
    topic_label: String,
    headline: String,
    dek: String,
    sentiment: String,
    sentiment_label: String,
    author: &'static str,
    outlet: String,
    time: String,
    sources_href: String,
    date: String,
    body: Vec<Section>,
    read_minutes: usize,
}

#[derive(Serialize)]
struct ReviewView {
    #[serde(flatten)]
    article: ArticleView,
    status: &'static str,
}

fn article_view(article: Article, now: DateTime<Utc>) -> ArticleView {
    ArticleView {
        id: article.id.to_string(),
        slug: slug(&article),
        time: relative_time(article.published_at, now),
        date: article.published_at.format("%b %-d, %Y").to_string(),
        read_minutes: read_minutes(&article),
        topic_label: article.topic,
        headline: article.headline,
        dek: article.dek,
        sentiment: article.sentiment,
        sentiment_label: article.sentiment_label,
        author: BYLINE,
        outlet: article.source_outlet,
        sources_href: article.source_url,
        body: article.body,
    }
}

fn review_view(article: Article, now: DateTime<Utc>) -> ReviewView {
    let status = article.status.as_str();
    ReviewView {
        article: article_view(article, now),
        status,
    }
}

fn article_not_found() -> Response {
    web::error(StatusCode::NOT_FOUND, "article not found")
}

async fn articles(State(handler): State<Arc<HttpHandler>>) -> Response {
    let list = match handler.articles.list_published(DEFAULT_LIST_LIMIT).await {
        Ok(list) => list,
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "List published articles");
            return web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not load articles");
        }
    };
    let now = Utc::now();
    let views: Vec<ArticleView> = list
        .into_iter()
        .map(|article| article_view(article, now))
        .collect();
    web::json(StatusCode::OK, &json_object("articles", &views))
}

#[derive(Serialize)]
struct SitemapView {
    slug: String,
    #[serde(serialize_with = "web::serialize_time")]
    updated_at: DateTime<Utc>,
}

async fn sitemap(State(handler): State<Arc<HttpHandler>>) -> Response {
    match handler.articles.list_for_sitemap(SITEMAP_LIMIT).await {
        Ok(stories) => {
            let views: Vec<SitemapView> = stories
                .into_iter()
                .map(|story| SitemapView {
                    slug: slug_of(story.id, &story.headline),
                    updated_at: story.updated_at,
                })
                .collect();
            web::json(StatusCode::OK, &json_object("articles", &views))
        }
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "List articles for the sitemap");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not load articles")
        }
    }
}

fn json_object<'a, T: Serialize>(
    name: &'static str,
    value: &'a T,
) -> std::collections::BTreeMap<&'static str, &'a T> {
    std::collections::BTreeMap::from([(name, value)])
}

async fn article(State(handler): State<Arc<HttpHandler>>, Path(slug): Path<String>) -> Response {
    let Some(id) = id_from_slug(&slug) else {
        return article_not_found();
    };
    match handler.articles.get_published(id).await {
        Ok(Some(article)) => {
            let view = article_view(article, Utc::now());
            web::json(StatusCode::OK, &json_object("article", &view))
        }
        Ok(None) => article_not_found(),
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "Get published article");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not load article")
        }
    }
}

async fn editor(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let editor = handler.reviewer(&viewer).await.is_some();
    web::json(StatusCode::OK, &json!({ "editor": editor }))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ImageRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    url: String,
    #[serde(deserialize_with = "web::null_as_default")]
    alt: String,
    #[serde(deserialize_with = "web::null_as_default")]
    caption: String,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct BlockRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    heading: String,
    #[serde(deserialize_with = "web::null_as_default")]
    text: String,
    image: Option<ImageRequest>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SectionRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    layout: String,
    #[serde(deserialize_with = "web::null_as_default")]
    parts: Vec<Option<BlockRequest>>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct EditRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    topic: String,
    #[serde(deserialize_with = "web::null_as_default")]
    headline: String,
    #[serde(deserialize_with = "web::null_as_default")]
    dek: String,
    #[serde(deserialize_with = "web::null_as_default")]
    body: Vec<Option<SectionRequest>>,
}

impl From<BlockRequest> for Block {
    fn from(request: BlockRequest) -> Self {
        Self {
            heading: request.heading,
            text: request.text,
            image: request.image.map(|image| Image {
                url: image.url,
                alt: image.alt,
                caption: image.caption,
            }),
        }
    }
}

impl From<EditRequest> for ArticleEdit {
    fn from(request: EditRequest) -> Self {
        let section = |section: SectionRequest| Section {
            layout: section.layout,
            parts: section
                .parts
                .into_iter()
                .map(|part| part.unwrap_or_default().into())
                .collect(),
        };
        Self {
            topic: request.topic,
            headline: request.headline,
            dek: request.dek,
            body: request
                .body
                .into_iter()
                .map(|entry| section(entry.unwrap_or_default()))
                .collect(),
        }
    }
}

async fn read_object<T: Default + serde::de::DeserializeOwned>(
    body: Body,
    limit: usize,
) -> Option<T> {
    let bytes = web::read_body(body, limit).await.ok()?;
    let first = bytes.iter().find(|byte| !byte.is_ascii_whitespace())?;
    if !matches!(first, b'{' | b'n') {
        return None;
    }
    web::parse_json::<Option<T>>(&bytes)
        .ok()
        .map(Option::unwrap_or_default)
}

async fn edit(
    State(handler): State<Arc<HttpHandler>>,
    Path(id): Path<String>,
    viewer: Viewer,
    request: Request,
) -> Response {
    let Some(review) = handler.reviewer(&viewer).await else {
        return web::error(StatusCode::FORBIDDEN, "not an editor");
    };
    let Ok(id) = Uuid::parse_str(&id) else {
        return article_not_found();
    };
    let Some(body) = read_object::<EditRequest>(request.into_body(), MAX_EDIT_BYTES).await else {
        return web::error(StatusCode::BAD_REQUEST, "invalid edit");
    };
    let edit = match clean_edit(&body.into()) {
        Ok(edit) => edit,
        Err(EditorialError::InvalidEdit(reason)) => {
            return web::error(StatusCode::BAD_REQUEST, &reason);
        }
        Err(_) => return web::error(StatusCode::BAD_REQUEST, "invalid edit"),
    };
    let author = EditAuthor {
        clerk_user_id: viewer.clerk_user_id().unwrap_or_default().to_string(),
        via: EditChannel::Site,
    };
    match review.update_content(id, &edit, &author).await {
        Ok(Some(saved)) => {
            tracing::info!(article_id = %id, "Article edited");
            let view = review_view(saved, Utc::now());
            web::json(StatusCode::OK, &json_object("article", &view))
        }
        Ok(None) => article_not_found(),
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "Update article content");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not save article")
        }
    }
}

async fn review_queue(
    State(handler): State<Arc<HttpHandler>>,
    RawQuery(query): RawQuery,
    viewer: Viewer,
) -> Response {
    let Some(review) = handler.reviewer(&viewer).await else {
        return web::error(StatusCode::FORBIDDEN, "not a reviewer");
    };
    let requested = query_value(query.as_deref().unwrap_or_default(), "status");
    let status = if requested.is_empty() {
        Ok(Status::PendingReview)
    } else {
        Status::parse(&requested)
    };
    let Ok(status) = status else {
        return web::error(StatusCode::BAD_REQUEST, "invalid status");
    };
    let list = match review.list_by_status(status, REVIEW_LIST_LIMIT).await {
        Ok(list) => list,
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "List articles for review");
            return web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not load articles");
        }
    };
    let now = Utc::now();
    let views: Vec<ReviewView> = list
        .into_iter()
        .map(|article| review_view(article, now))
        .collect();
    web::json(StatusCode::OK, &json_object("articles", &views))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct StatusRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    status: String,
}

async fn review(
    State(handler): State<Arc<HttpHandler>>,
    Path(id): Path<String>,
    viewer: Viewer,
    request: Request,
) -> Response {
    let Some(review) = handler.reviewer(&viewer).await else {
        return web::error(StatusCode::FORBIDDEN, "not a reviewer");
    };
    let Ok(id) = Uuid::parse_str(&id) else {
        return article_not_found();
    };
    let status = read_object::<StatusRequest>(request.into_body(), MAX_REVIEW_BYTES)
        .await
        .and_then(|body| Status::parse(&body.status).ok());
    let Some(status) = status else {
        return web::error(StatusCode::BAD_REQUEST, "invalid status");
    };
    match review.set_status(id, status).await {
        Ok(true) => web::json(
            StatusCode::OK,
            &json!({ "id": id.to_string(), "status": status.as_str() }),
        ),
        Ok(false) => article_not_found(),
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "Set article status");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not update article",
            )
        }
    }
}

enum UploadError {
    TooLarge,
    NoField,
    Rejected(String),
    Failed(String),
}

impl From<multer::Error> for UploadError {
    fn from(error: multer::Error) -> Self {
        match error {
            multer::Error::StreamSizeExceeded { .. } => Self::TooLarge,
            other => Self::Failed(other.to_string()),
        }
    }
}

fn multipart_boundary(headers: &HeaderMap) -> Option<String> {
    let content_type = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
    let (media_type, _) = content_type.split_once(';')?;
    let media_type = media_type.trim().to_ascii_lowercase();
    if media_type != "multipart/form-data" && media_type != "multipart/mixed" {
        return None;
    }
    let as_form = format!(
        "multipart/form-data{}",
        &content_type[content_type.find(';')?..]
    );
    multer::parse_boundary(as_form)
        .ok()
        .filter(|boundary| !boundary.is_empty())
}

async fn read_picture_field(body: Body, boundary: String) -> Result<Vec<u8>, UploadError> {
    let constraints =
        Constraints::new().size_limit(SizeLimit::new().whole_stream(MAX_PICTURE_REQUEST_BYTES));
    let mut multipart = Multipart::with_constraints(body.into_data_stream(), boundary, constraints);
    loop {
        let field = match multipart.next_field().await {
            Ok(field) => field,
            Err(multer::Error::IncompleteStream) => None,
            Err(error) => return Err(error.into()),
        };
        let Some(mut field) = field else {
            return Err(UploadError::NoField);
        };
        if field.name() != Some(PICTURE_FIELD_NAME) {
            continue;
        }
        let mut picture = Vec::new();
        while let Some(chunk) = field.chunk().await? {
            picture.extend_from_slice(&chunk);
            if picture.len() > MAX_MIRRORED_IMAGE_BYTES {
                return Err(UploadError::TooLarge);
            }
        }
        return Ok(picture);
    }
}

async fn store_picture(
    pictures: &dyn PictureStore,
    body: Body,
    boundary: String,
) -> Result<String, UploadError> {
    let picture = read_picture_field(body, boundary).await?;
    pictures
        .store_upload(Uuid::new_v4(), picture)
        .await
        .map_err(|error| match error {
            MirrorError::Rejected(rejected) => UploadError::Rejected(rejected.reason),
            MirrorError::Failed(error) => UploadError::Failed(format!("{error:#}")),
        })
}

async fn picture_upload(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    request: Request,
) -> Response {
    if handler.reviewer(&viewer).await.is_none() {
        return web::error(StatusCode::FORBIDDEN, "not an editor");
    }
    let Some(pictures) = &handler.pictures else {
        return web::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "picture storage is not set up",
        );
    };
    let Some(boundary) = multipart_boundary(request.headers()) else {
        return web::error(
            StatusCode::BAD_REQUEST,
            "send the picture as multipart form data",
        );
    };
    match store_picture(pictures.as_ref(), request.into_body(), boundary).await {
        Ok(url) => web::json(StatusCode::OK, &json!({ "url": url })),
        Err(UploadError::TooLarge) => web::error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the picture is larger than 10 MB",
        ),
        Err(UploadError::NoField) => web::error(
            StatusCode::BAD_REQUEST,
            "add the picture as the \"image\" field",
        ),
        Err(UploadError::Rejected(reason)) => web::error(StatusCode::BAD_REQUEST, &reason),
        Err(UploadError::Failed(error)) => {
            tracing::error!(%error, "Store uploaded picture");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not store the picture",
            )
        }
    }
}

async fn missing_picture() -> Response {
    web::text_error(StatusCode::NOT_FOUND, "404 page not found")
}

async fn article_picture(
    State(handler): State<Arc<HttpHandler>>,
    Path(path): Path<String>,
) -> Response {
    let Some(images) = handler
        .images
        .as_ref()
        .filter(|_| PICTURE_KEY.is_match(&path))
    else {
        return missing_picture().await;
    };
    match images.get_object(&format!("articles/{path}")).await {
        Ok((body, content_type)) => (
            [
                (header::CONTENT_TYPE, content_type),
                (header::CACHE_CONTROL, PICTURE_CACHE_CONTROL.to_string()),
            ],
            body,
        )
            .into_response(),
        Err(ObjectError::NotFound) => missing_picture().await,
        Err(error) => {
            tracing::error!(%error, "Read article picture");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not load picture")
        }
    }
}

#[cfg(test)]
mod tests;
