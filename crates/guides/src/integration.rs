use std::sync::Arc;

use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use rt_core::web;
use serde::Serialize;

use crate::application::GuideService;
use crate::domain::{Error, LINK_LIFETIME};

pub struct HttpHandler {
    guides: Arc<GuideService>,
}

impl HttpHandler {
    pub fn new(guides: Arc<GuideService>) -> Self {
        Self { guides }
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/guides/{id}/link", get(link))
        .with_state(handler)
}

#[derive(Serialize)]
struct LinkView {
    url: String,
    expires_in: u64,
}

async fn link(
    State(handler): State<Arc<HttpHandler>>,
    path: Result<Path<String>, PathRejection>,
) -> Response {
    let id = path.map(|Path(id)| id).unwrap_or_default();
    let mut response = match handler.guides.download_link(&id).await {
        Ok(url) => web::json(
            StatusCode::OK,
            &LinkView {
                url,
                expires_in: LINK_LIFETIME.as_secs(),
            },
        ),
        Err(Error::UnknownGuide) => web::error(StatusCode::NOT_FOUND, "guide not found"),
        Err(Error::NotConfigured) => web::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "guide downloads are not available yet",
        ),
        Err(error) => {
            tracing::error!(guide = id, error = %error, "Guide link failed");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use async_trait::async_trait;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    use super::*;
    use crate::application::LinkSigner;

    struct Echo;

    #[async_trait]
    impl LinkSigner for Echo {
        async fn signed_link(
            &self,
            key: &str,
            download_name: &str,
            lifetime: Duration,
        ) -> anyhow::Result<String> {
            Ok(format!(
                "https://bucket.test/{key}?name={download_name}&expires={}",
                lifetime.as_secs()
            ))
        }
    }

    async fn get_link(service: GuideService, id: &str) -> (StatusCode, String) {
        let router = public_routes(Arc::new(HttpHandler::new(Arc::new(service))));
        let response = router
            .oneshot(
                Request::get(format!("/api/v1/guides/{id}/link"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn a_known_guide_gets_a_short_lived_link() {
        let service = GuideService::new(Some(Arc::new(Echo)));
        let (status, body) = get_link(service, "brrrr").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("brrrr-investors-ultimate-guide.pdf"));
        assert!(body.contains("\"expires_in\":300"));
    }

    #[tokio::test]
    async fn an_unknown_guide_is_not_found() {
        let service = GuideService::new(Some(Arc::new(Echo)));
        let (status, _) = get_link(service, "../secrets").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn without_a_bucket_downloads_are_unavailable() {
        let (status, _) = get_link(GuideService::new(None), "brrrr").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }
}
