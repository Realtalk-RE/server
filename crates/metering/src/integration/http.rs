use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use rt_core::accounts::Viewer;
use rt_core::web;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::application::MeterService;
use crate::domain::MeterError;

const MAX_BODY: usize = 4 << 10;
const INVALID_JSON: &str = "invalid JSON request";
const ONE_OBJECT: &str = "request body must contain one JSON object";

pub struct HttpHandler {
    service: MeterService,
}

impl HttpHandler {
    pub fn new(service: MeterService) -> Self {
        Self { service }
    }
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/meter", post(use_meter))
        .with_state(handler)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct UseRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    kind: String,
    #[serde(deserialize_with = "web::null_as_default")]
    item: String,
}

#[derive(Serialize)]
struct UseView {
    allowed: bool,
    member: bool,
    used: i64,
    limit: i64,
}

fn decode(body: &[u8]) -> Result<UseRequest, &'static str> {
    let mut decoder = serde_json::Deserializer::from_slice(body);
    let value = Value::deserialize(&mut decoder).map_err(|_| INVALID_JSON)?;
    let request = match value {
        Value::Null => UseRequest::default(),
        Value::Object(_) => serde_json::from_value(value).map_err(|_| INVALID_JSON)?,
        _ => return Err(INVALID_JSON),
    };
    decoder.end().map_err(|_| ONE_OBJECT)?;
    Ok(request)
}

async fn use_meter(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    body: Body,
) -> Response {
    let Some(account_id) = viewer.user_id() else {
        return web::error(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let request = match web::read_body(body, MAX_BODY).await {
        Ok(bytes) => decode(&bytes),
        Err(_) => Err(INVALID_JSON),
    };
    let request = match request {
        Ok(request) => request,
        Err(message) => return web::error(StatusCode::BAD_REQUEST, message),
    };

    let result = handler
        .service
        .use_meter(&viewer, account_id, &request.kind, &request.item)
        .await;
    match result {
        Ok(result) => {
            let mut response = web::json(
                StatusCode::OK,
                &UseView {
                    allowed: result.allowed,
                    member: result.member,
                    used: result.used,
                    limit: result.limit,
                },
            );
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error @ MeterError::InvalidUse) => {
            web::error(StatusCode::BAD_REQUEST, &error.to_string())
        }
        Err(MeterError::Other(error)) => {
            tracing::error!(error = %error, "Meter use");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not check your free uses",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use axum::http::Request;
    use rt_core::accounts::Identity;
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::*;
    use crate::application::tests::{Membership, MemoryStore};

    async fn call(body: &str, signed_in: bool) -> (StatusCode, String) {
        let handler = HttpHandler::new(MeterService::new(
            Arc::new(MemoryStore::default()),
            Arc::new(Membership(false)),
        ));
        let mut request = Request::post("/api/v1/meter")
            .body(Body::from(body.to_string()))
            .unwrap();
        if signed_in {
            request.extensions_mut().insert(Identity {
                user_id: Uuid::new_v4(),
                clerk_user_id: "user_1".into(),
            });
        }
        let response = routes(Arc::new(handler)).oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn reports_the_use() {
        let (status, body) = call(r#"{"kind":"article","item":"a"}"#, true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            "{\"allowed\":true,\"member\":false,\"used\":1,\"limit\":5}\n"
        );
    }

    #[tokio::test]
    async fn rejects_bad_requests_with_the_go_messages() {
        let cases = [
            ("nope", INVALID_JSON),
            (r#"{"kind":"article","item":"a","x":1}"#, INVALID_JSON),
            (r#"{"kind":"article","item":"a"}{}"#, ONE_OBJECT),
            ("null", "invalid meter use"),
        ];
        for (body, message) in cases {
            let (status, answer) = call(body, true).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(answer, format!("{{\"error\":\"{message}\"}}\n"));
        }
        assert_eq!(call("{}", false).await.0, StatusCode::UNAUTHORIZED);
    }
}
