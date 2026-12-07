use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use rt_core::web;
use tower_http::catch_panic::CatchPanicLayer;

const MAX_TRACKED_CLIENTS: usize = 10_000;
const RATE_LIMITED_BODY: &str = r#"{"error":"too many requests"}"#;
const INTERNAL_ERROR_BODY: &str = r#"{"error":"internal server error"}"#;
const ARTICLE_IMAGE_PREFIX: &str = "/api/v1/article-images/";

#[derive(Debug, Clone, Copy)]
pub struct RateLimiterConfig {
    pub requests_per_window: u32,
    pub window: Duration,
}

impl RateLimiterConfig {
    pub fn api() -> Self {
        Self {
            requests_per_window: 60,
            window: Duration::from_secs(60),
        }
    }

    pub fn cached_images() -> Self {
        Self {
            requests_per_window: 600,
            window: Duration::from_secs(60),
        }
    }
}

struct ClientWindow {
    count: u32,
    ends: Instant,
}

pub struct RateLimiter {
    config: RateLimiterConfig,
    clients: Mutex<HashMap<String, ClientWindow>>,
}

impl RateLimiter {
    pub fn new(config: RateLimiterConfig) -> Self {
        Self {
            config,
            clients: Mutex::new(HashMap::new()),
        }
    }

    fn allow(&self, key: &str, now: Instant) -> bool {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if clients.len() >= MAX_TRACKED_CLIENTS {
            clients.retain(|_, window| now <= window.ends);
        }
        match clients.get_mut(key) {
            Some(window) if now <= window.ends => {
                if window.count >= self.config.requests_per_window {
                    return false;
                }
                window.count += 1;
                true
            }
            _ => {
                clients.insert(
                    key.to_string(),
                    ClientWindow {
                        count: 1,
                        ends: now + self.config.window,
                    },
                );
                true
            }
        }
    }
}

#[derive(Clone)]
struct Limiters {
    api: Arc<RateLimiter>,
    images: Arc<RateLimiter>,
}

pub fn protect(router: Router) -> Router {
    let limiters = Limiters {
        api: Arc::new(RateLimiter::new(RateLimiterConfig::api())),
        images: Arc::new(RateLimiter::new(RateLimiterConfig::cached_images())),
    };
    router
        .layer(from_fn_with_state(limiters, rate_limit))
        .layer(from_fn(require_https))
        .layer(from_fn(security_headers))
        .layer(CatchPanicLayer::custom(panic_response))
}

async fn rate_limit(State(limiters): State<Limiters>, request: Request, next: Next) -> Response {
    let limiter = if is_article_image_read(request.method(), request.uri().path()) {
        &limiters.images
    } else {
        &limiters.api
    };
    if limiter.allow(&client_ip(&request), Instant::now()) {
        return next.run(request).await;
    }
    (
        StatusCode::TOO_MANY_REQUESTS,
        [
            (
                header::RETRY_AFTER,
                limiter.config.window.as_secs().to_string(),
            ),
            (header::CONTENT_TYPE, "application/json".to_string()),
        ],
        RATE_LIMITED_BODY,
    )
        .into_response()
}

fn is_article_image_read(method: &Method, path: &str) -> bool {
    (method == Method::GET || method == Method::HEAD)
        && clean_path(path).starts_with(ARTICLE_IMAGE_PREFIX)
}

fn clean_path(path: &str) -> String {
    let mut segments = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    format!("/{}", segments.join("/"))
}

fn client_ip(request: &Request) -> String {
    let forwarded = request
        .headers()
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(address) = forwarded {
        return address.to_string();
    }
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip().to_string())
        .unwrap_or_default()
}

async fn require_https(request: Request, next: Next) -> Response {
    let plain = request
        .headers()
        .get("x-forwarded-proto")
        .is_some_and(|proto| !proto.is_empty() && proto != "https");
    if plain {
        return web::text_error(StatusCode::BAD_REQUEST, "HTTPS required");
    }
    next.run(request).await
}

async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    response
}

fn panic_response(panic: Box<dyn std::any::Any + Send + 'static>) -> Response {
    let detail = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("unknown panic");
    tracing::error!(error = detail, "Panic recovered");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        [(header::CONTENT_TYPE, "application/json")],
        INTERNAL_ERROR_BODY,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::routing::get;
    use tower::ServiceExt;

    use super::*;

    fn app() -> Router {
        protect(
            Router::new()
                .route("/", get(|| async { "ok" }))
                .route("/api/v1/article-images/{*path}", get(|| async { "img" }))
                .route(
                    "/panic",
                    get(|| async {
                        if true {
                            panic!("boom");
                        }
                        "unreachable"
                    }),
                ),
        )
    }

    async fn call(app: &Router, uri: &str, headers: &[(&str, &str)]) -> Response {
        let mut request = Request::builder().uri(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        app.clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    #[test]
    fn limiter_counts_per_client_and_resets() {
        let limiter = RateLimiter::new(RateLimiterConfig {
            requests_per_window: 2,
            window: Duration::from_secs(60),
        });
        let start = Instant::now();
        assert!(limiter.allow("a", start));
        assert!(limiter.allow("a", start));
        assert!(!limiter.allow("a", start));
        assert!(limiter.allow("b", start));
        assert!(limiter.allow("a", start + Duration::from_secs(61)));
    }

    #[tokio::test]
    async fn sets_security_headers() {
        let response = call(&app(), "/", &[]).await;
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_eq!(response.headers()["x-frame-options"], "DENY");
        assert_eq!(response.headers()["referrer-policy"], "no-referrer");
    }

    #[tokio::test]
    async fn rejects_forwarded_plain_http_only() {
        let app = app();
        let rejected = call(&app, "/", &[("x-forwarded-proto", "http")]).await;
        assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
        let allowed = call(&app, "/", &[("x-forwarded-proto", "https")]).await;
        assert_eq!(allowed.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn article_images_have_their_own_budget() {
        let app = app();
        let client = [("x-forwarded-for", "1.2.3.4, 10.0.0.1")];
        for _ in 0..60 {
            assert_eq!(call(&app, "/", &client).await.status(), StatusCode::OK);
        }
        let limited = call(&app, "/", &client).await;
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(limited.headers()["retry-after"], "60");
        let image = call(&app, "/api/v1/article-images/a.jpg", &client).await;
        assert_eq!(image.status(), StatusCode::OK);
        let traversal = call(&app, "/api/v1/article-images/../x", &client).await;
        assert_eq!(traversal.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn panics_become_json_500s() {
        let response = call(&app(), "/panic", &[]).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(response.headers()["content-type"], "application/json");
    }
}
