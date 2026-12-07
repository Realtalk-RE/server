use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::from_fn_with_state;
use axum::response::Response;
use axum::routing::get;
use rt_auth::AuthService;
use rt_core::web;
use sqlx::PgPool;
use tower::ServiceExt;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

const API_PREFIX: &str = "/api/v1/";
const READINESS_TIMEOUT: Duration = Duration::from_secs(2);

pub struct RouteGroups {
    pub open: Router,
    pub optional_auth: Router,
    pub required_auth: Router,
}

#[derive(Clone)]
struct Guarded {
    not_found: Router,
    not_allowed: Router,
}

pub fn assemble(
    groups: RouteGroups,
    auth: Arc<AuthService>,
    pool: PgPool,
    origins: &[String],
) -> Router {
    let health_routes = Router::new()
        .route("/health", get(|| async { "OK" }))
        .route("/ready", get(ready).with_state(pool));

    let guarded = Guarded {
        not_found: guard(auth.clone(), StatusCode::NOT_FOUND, "404 page not found"),
        not_allowed: guard(
            auth.clone(),
            StatusCode::METHOD_NOT_ALLOWED,
            "Method Not Allowed",
        ),
    };

    let router = health_routes
        .merge(groups.open)
        .merge(
            groups
                .optional_auth
                .route_layer(from_fn_with_state(auth.clone(), rt_auth::optional)),
        )
        .merge(
            groups
                .required_auth
                .route_layer(from_fn_with_state(auth, rt_auth::require)),
        )
        .fallback_service(
            Router::new()
                .fallback(unmatched)
                .with_state(guarded.clone()),
        )
        .method_not_allowed_fallback(move |request: Request| wrong_method(guarded, request))
        .layer(cors(origins));

    rt_middleware::protect(router)
}

fn guard(auth: Arc<AuthService>, status: StatusCode, message: &'static str) -> Router {
    Router::new()
        .fallback(move || async move { web::text_error(status, message) })
        .layer(from_fn_with_state(auth, rt_auth::require))
}

async fn unmatched(State(guarded): State<Guarded>, request: Request) -> Response {
    if !request.uri().path().starts_with(API_PREFIX) {
        return web::text_error(StatusCode::NOT_FOUND, "404 page not found");
    }
    forward(guarded.not_found, request).await
}

async fn wrong_method(guarded: Guarded, request: Request) -> Response {
    if !request.uri().path().starts_with(API_PREFIX) {
        return web::text_error(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
    }
    forward(guarded.not_allowed, request).await
}

async fn forward(router: Router, request: Request) -> Response {
    match router.oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

fn cors(origins: &[String]) -> CorsLayer {
    let allow_any = origins.is_empty() || origins.iter().any(|origin| origin == "*");
    let allowed = if allow_any {
        AllowOrigin::from(Any)
    } else {
        AllowOrigin::list(
            origins
                .iter()
                .filter_map(|origin| HeaderValue::from_str(origin).ok()),
        )
    };
    CorsLayer::new()
        .allow_origin(allowed)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
}

async fn ready(State(pool): State<PgPool>) -> Response {
    let ping =
        tokio::time::timeout(READINESS_TIMEOUT, sqlx::query("SELECT 1").execute(&pool)).await;
    let failure = match ping {
        Ok(Ok(_)) => return axum::response::IntoResponse::into_response("READY"),
        Ok(Err(error)) => error.to_string(),
        Err(elapsed) => elapsed.to_string(),
    };
    tracing::error!(error = failure, "Database readiness check failed");
    web::text_error(StatusCode::SERVICE_UNAVAILABLE, "NOT READY")
}
