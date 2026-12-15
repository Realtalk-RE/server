use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use rt_core::accounts::Viewer;
use rt_core::web::{self, null_as_default};
use serde::{Deserialize, Serialize};

use crate::application::TrafficService;
use crate::domain::{Error, PageStats, WINDOW_DAYS};

const MAX_REQUEST_BYTES: usize = 2 << 10;

pub struct HttpHandler {
    traffic: Arc<TrafficService>,
}

impl HttpHandler {
    pub fn new(traffic: Arc<TrafficService>) -> Self {
        Self { traffic }
    }
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/traffic/visit", post(visit))
        .route("/api/v1/traffic/summary", get(summary))
        .with_state(handler)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct VisitRequest {
    #[serde(deserialize_with = "null_as_default")]
    path: String,
    #[serde(deserialize_with = "null_as_default")]
    visitor: String,
}

#[derive(Serialize)]
struct PageView {
    path: String,
    views: i64,
    visitors: i64,
}

#[derive(Serialize)]
struct SummaryEnvelope {
    window_days: i64,
    pages: Vec<PageView>,
}

async fn visit(State(handler): State<Arc<HttpHandler>>, viewer: Viewer, body: Body) -> Response {
    let request: VisitRequest = match web::read_json(body, MAX_REQUEST_BYTES).await {
        Ok(request) => request,
        Err(_) => return web::error(StatusCode::BAD_REQUEST, "invalid JSON request"),
    };
    match handler
        .traffic
        .record(&viewer, &request.path, &request.visitor)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failure("record page visit", error),
    }
}

async fn summary(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    match handler.traffic.summary(&viewer).await {
        Ok(pages) => web::json(
            StatusCode::OK,
            &SummaryEnvelope {
                window_days: WINDOW_DAYS,
                pages: pages.into_iter().map(page_view).collect(),
            },
        ),
        Err(error) => failure("summarise page visits", error),
    }
}

fn page_view(stats: PageStats) -> PageView {
    PageView {
        path: stats.path,
        views: stats.views,
        visitors: stats.visitors,
    }
}

fn failure(action: &str, error: Error) -> Response {
    match error {
        Error::Invalid(message) => web::error(StatusCode::BAD_REQUEST, message),
        Error::Forbidden => web::error(StatusCode::FORBIDDEN, "not an editor"),
        Error::Store(error) => {
            tracing::error!(action, error = %error, "Traffic request failed");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}
