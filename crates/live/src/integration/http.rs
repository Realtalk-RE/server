use std::sync::Arc;

use axum::Router;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use rt_core::web;
use serde::Serialize;

use crate::application::StatusReporter;
use crate::domain::VideoItem;

pub struct HttpHandler {
    live: Arc<dyn StatusReporter>,
}

impl HttpHandler {
    pub fn new(live: Arc<dyn StatusReporter>) -> Self {
        Self { live }
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/live", get(status))
        .route("/api/v1/videos", get(videos))
        .with_state(handler)
}

#[derive(Serialize)]
struct VideosBody {
    videos: Vec<VideoItem>,
}

async fn videos(State(handler): State<Arc<HttpHandler>>, RawQuery(query): RawQuery) -> Response {
    let limit = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "limit")
        .and_then(|(_, value)| value.parse::<i64>().ok())
        .unwrap_or(0);
    let videos = handler.live.videos(limit).await;
    cached("public, max-age=60", &VideosBody { videos })
}

async fn status(State(handler): State<Arc<HttpHandler>>) -> Response {
    cached("public, max-age=30", &handler.live.status().await)
}

fn cached<T: Serialize>(cache_control: &'static str, body: &T) -> Response {
    let mut response = web::json(StatusCode::OK, body);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    response
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use tower::ServiceExt;

    use super::*;
    use crate::domain::Status;

    struct StubReporter;

    #[async_trait]
    impl StatusReporter for StubReporter {
        async fn status(&self) -> Status {
            Status::default()
        }

        async fn videos(&self, limit: i64) -> Vec<VideoItem> {
            vec![VideoItem {
                id: limit.to_string(),
                ..VideoItem::default()
            }]
        }
    }

    #[tokio::test]
    async fn routes_answer_with_go_json_and_cache_headers() {
        let routes = public_routes(Arc::new(HttpHandler::new(Arc::new(StubReporter))));
        for (path, cache, want) in [
            ("/api/v1/live", "public, max-age=30", "{\"live\":false}\n"),
            (
                "/api/v1/videos?limit=junk&limit=4",
                "public, max-age=60",
                "{\"videos\":[{\"id\":\"0\",\"title\":\"\",\"url\":\"\",\"thumbnail\":\"\",\"duration\":\"\",\"published_at\":\"\"}]}\n",
            ),
        ] {
            let request = Request::get(path).body(Body::empty()).unwrap();
            let response = routes.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CACHE_CONTROL], cache);
            assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert_eq!(body, want.as_bytes());
        }
    }
}
