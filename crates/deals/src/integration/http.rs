use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use rt_core::accounts::Viewer;
use rt_core::web::{self, BodyError};
use serde::Serialize;
use serde_json::json;

use crate::application::{Saved, Service};
use crate::domain::{Deal, DealError, DealInput};

const MAX_REQUEST_BYTES: usize = 128 << 10;

pub struct HttpHandler {
    deals: Arc<Service>,
}

impl HttpHandler {
    pub fn new(deals: Arc<Service>) -> Self {
        Self { deals }
    }
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/deals", get(list))
        .route("/api/v1/deals/{key}", put(save).delete(remove))
        .with_state(handler)
}

#[derive(Serialize)]
struct ListView {
    deals: Vec<Deal>,
}

fn failure(action: &str, error: DealError) -> Response {
    match error {
        DealError::Invalid(_) => web::error(StatusCode::BAD_REQUEST, &error.to_string()),
        DealError::TooMany => web::error(StatusCode::UNPROCESSABLE_ENTITY, &error.to_string()),
        DealError::Store(error) => {
            tracing::error!(action, error = %format!("{error:#}"), "Deal request failed");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

fn unauthenticated() -> Response {
    web::error(StatusCode::UNAUTHORIZED, "authentication required")
}

fn not_found() -> Response {
    web::error(StatusCode::NOT_FOUND, "not found")
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("application/json"))
}

async fn read_input(headers: &HeaderMap, body: Body) -> Result<DealInput, Response> {
    if !is_json(headers) {
        return Err(web::error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content type must be application/json",
        ));
    }
    let bytes = web::read_body(body, MAX_REQUEST_BYTES)
        .await
        .map_err(|error| match error {
            BodyError::TooLarge => {
                web::error(StatusCode::PAYLOAD_TOO_LARGE, "request body is too large")
            }
            BodyError::Invalid(_) => {
                web::error(StatusCode::BAD_REQUEST, "request body is not valid JSON")
            }
        })?;
    serde_json::from_slice(&bytes)
        .map_err(|_| web::error(StatusCode::BAD_REQUEST, "request body is not a valid deal"))
}

async fn list(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    match handler.deals.list(owner).await {
        Ok(deals) => {
            let mut response = web::json(StatusCode::OK, &ListView { deals });
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => failure("list", error),
    }
}

async fn save(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    let Ok(Path(key)) = path else {
        return not_found();
    };
    let input = match read_input(&headers, body).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    match handler.deals.save(owner, &key, input).await {
        Ok(Saved::Stored(deal)) => web::json(StatusCode::OK, &deal),
        Ok(Saved::Stale(deal)) => web::json(
            StatusCode::CONFLICT,
            &json!({ "error": "a newer copy is already saved", "deal": deal }),
        ),
        Err(error) => failure("save", error),
    }
}

async fn remove(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: Result<Path<String>, PathRejection>,
) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    let Ok(Path(key)) = path else {
        return not_found();
    };
    match handler.deals.delete(owner, &key).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failure("remove", error),
    }
}
