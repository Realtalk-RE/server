use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use chrono::{DateTime, Utc};
use rt_core::web;
use serde::Serialize;

use crate::application::CreatorFeed;
use crate::domain::{Concept, Creator, Post};

const CACHE_CONTROL: &str = "public, max-age=300";

pub struct HttpHandler {
    feed: CreatorFeed,
    concepts: Vec<Concept>,
}

impl HttpHandler {
    pub fn new(feed: CreatorFeed, concepts: Vec<Concept>) -> Self {
        Self { feed, concepts }
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/feed/creators", get(latest))
        .route("/api/v1/feed/concepts", get(concepts))
        .with_state(handler)
}

#[derive(Serialize)]
struct PostView<'a> {
    id: String,
    platform: &'static str,
    creator: &'a str,
    title: &'a str,
    text: &'a str,
    url: &'a str,
    image_url: &'a str,
    #[serde(serialize_with = "web::serialize_time")]
    published_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct Body<'a> {
    posts: Vec<PostView<'a>>,
}

fn view<'a>((creator, post): &'a (&Creator, Post)) -> PostView<'a> {
    PostView {
        id: format!(
            "{}:{}:{}",
            post.platform.as_str(),
            post.handle,
            post.entry.id
        ),
        platform: post.platform.as_str(),
        creator: &creator.name,
        title: &post.entry.title,
        text: &post.entry.text,
        url: &post.entry.url,
        image_url: &post.entry.image_url,
        published_at: post.entry.published_at,
    }
}

#[derive(Serialize)]
struct ConceptsBody<'a> {
    concepts: &'a [Concept],
}

fn cached<T: Serialize>(body: &T) -> Response {
    let mut response = web::json(StatusCode::OK, body);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL),
    );
    response
}

async fn concepts(State(handler): State<Arc<HttpHandler>>) -> Response {
    cached(&ConceptsBody {
        concepts: &handler.concepts,
    })
}

async fn latest(
    State(handler): State<Arc<HttpHandler>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let limit = query.get("limit").and_then(|value| value.parse().ok());
    match handler.feed.latest(limit, Utc::now()).await {
        Ok(posts) => cached(&Body {
            posts: posts.iter().map(view).collect(),
        }),
        Err(error) => {
            tracing::error!(error = format!("{error:#}"), "Read creator feed");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not load creator posts",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use axum::body::{Body as RequestBody, to_bytes};
    use axum::http::Request;
    use chrono::TimeZone;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::*;
    use crate::application::{Follow, PostReader};
    use crate::domain::{Account, Entry, Platform};

    struct Posts(bool);

    #[async_trait]
    impl PostReader for Posts {
        async fn newest(&self, follows: &[Follow], _: i64) -> anyhow::Result<Vec<Post>> {
            anyhow::ensure!(self.0, "database is down");
            assert_eq!(follows.len(), 1);
            let post = |creator_id: &str, id: &str| Post {
                platform: Platform::Youtube,
                handle: "coach".to_string(),
                creator_id: creator_id.to_string(),
                entry: Entry {
                    id: id.to_string(),
                    title: format!("Title {id}"),
                    text: "Text".to_string(),
                    url: "https://example.com".to_string(),
                    image_url: String::new(),
                    published_at: Utc.with_ymd_and_hms(2026, 12, 20, 0, 0, 0).unwrap(),
                },
            };
            Ok(vec![
                post("removed", "0"),
                post("coach", "1"),
                post("coach", "2"),
            ])
        }
    }

    async fn call(working: bool, path: &str) -> (StatusCode, Option<String>, Value) {
        let creator = Creator {
            id: "coach".to_string(),
            name: "Coach".to_string(),
            why: "Fits.".to_string(),
            broad: false,
            accounts: vec![Account {
                platform: Platform::Youtube,
                handle: "coach".to_string(),
                url: "https://example.com".to_string(),
                title: String::new(),
                feed: String::new(),
            }],
        };
        let concept = Concept {
            id: "buy-right".to_string(),
            title: "Buy right".to_string(),
            text: "Pay less.".to_string(),
            book: "A Book".to_string(),
            author: "An Author".to_string(),
            link: None,
        };
        let feed = CreatorFeed::new(vec![creator], Arc::new(Posts(working)));
        let response = public_routes(Arc::new(HttpHandler::new(feed, vec![concept])))
            .oneshot(Request::get(path).body(RequestBody::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let cache = response
            .headers()
            .get(header::CACHE_CONTROL)
            .map(|value| value.to_str().unwrap().to_string());
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, cache, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn lists_posts_from_creators_still_in_the_directory() {
        let (status, cache, body) = call(true, "/api/v1/feed/creators").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cache.as_deref(), Some(CACHE_CONTROL));
        assert_eq!(body["posts"].as_array().unwrap().len(), 2);
        assert_eq!(
            body["posts"][0],
            json!({
                "id": "youtube:coach:1",
                "platform": "youtube",
                "creator": "Coach",
                "title": "Title 1",
                "text": "Text",
                "url": "https://example.com",
                "image_url": "",
                "published_at": "2026-12-20T00:00:00Z"
            })
        );
        let (_, _, body) = call(true, "/api/v1/feed/creators?limit=2").await;
        assert_eq!(body["posts"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn lists_book_concepts_with_their_source() {
        let (status, cache, body) = call(false, "/api/v1/feed/concepts").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cache.as_deref(), Some(CACHE_CONTROL));
        assert_eq!(body["concepts"][0]["book"], "A Book");
        assert_eq!(body["concepts"][0]["author"], "An Author");
    }

    #[tokio::test]
    async fn a_database_error_is_a_plain_500() {
        let (status, cache, body) = call(false, "/api/v1/feed/creators").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(cache, None);
        assert_eq!(body, json!({"error": "could not load creator posts"}));
    }
}
