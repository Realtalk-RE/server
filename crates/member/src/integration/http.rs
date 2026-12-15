use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use rt_core::accounts::Viewer;
use rt_core::web::{self, null_as_default};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::application::MemberService;
use crate::domain::{Answers, Error};

const MAX_REQUEST_BYTES: usize = 4 << 10;

pub struct HttpHandler {
    member: Arc<MemberService>,
}

impl HttpHandler {
    pub fn new(member: Arc<MemberService>) -> Self {
        Self { member }
    }
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/me/member", get(read).put(save))
        .with_state(handler)
}

#[derive(Serialize)]
struct AnswersView {
    role: String,
    strategies: Vec<String>,
    market_ids: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SaveRequest {
    #[serde(deserialize_with = "null_as_default")]
    role: String,
    #[serde(deserialize_with = "null_as_default")]
    strategies: Vec<String>,
    #[serde(deserialize_with = "null_as_default")]
    market_ids: Vec<String>,
}

async fn read(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    write_answers("read member answers", handler.member.answers(actor).await)
}

async fn save(State(handler): State<Arc<HttpHandler>>, viewer: Viewer, body: Body) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: SaveRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let answers = Answers {
        role: request.role,
        strategies: request.strategies,
        market_ids: request.market_ids,
    };
    write_answers(
        "save member answers",
        handler.member.save(actor, answers).await,
    )
}

fn write_answers(action: &str, result: Result<Answers, Error>) -> Response {
    match result {
        Ok(answers) => web::json(
            StatusCode::OK,
            &AnswersView {
                role: answers.role,
                strategies: answers.strategies,
                market_ids: answers.market_ids,
            },
        ),
        Err(Error::Invalid(message)) => web::error(StatusCode::BAD_REQUEST, message),
        Err(error) => {
            tracing::error!(action, error = %error, "Member request failed");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

fn require_actor(viewer: &Viewer) -> Result<Uuid, Response> {
    viewer
        .user_id()
        .ok_or_else(|| web::error(StatusCode::UNAUTHORIZED, "authentication required"))
}

async fn decode_json<T: DeserializeOwned + Default>(body: Body) -> Result<T, Response> {
    let invalid = || web::error(StatusCode::BAD_REQUEST, "invalid JSON request");
    let bytes = web::read_body(body, MAX_REQUEST_BYTES)
        .await
        .map_err(|_| invalid())?;
    let mut stream = serde_json::Deserializer::from_slice(&bytes).into_iter::<Value>();
    let request = match stream.next() {
        Some(Ok(Value::Null)) => T::default(),
        Some(Ok(value @ Value::Object(_))) => {
            serde_json::from_value(value).map_err(|_| invalid())?
        }
        _ => return Err(invalid()),
    };
    let rest = &bytes[stream.byte_offset()..];
    if !rest.iter().all(|byte| b" \t\r\n".contains(byte)) {
        return Err(web::error(
            StatusCode::BAD_REQUEST,
            "request body must contain one JSON object",
        ));
    }
    Ok(request)
}
