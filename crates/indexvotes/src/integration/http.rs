use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, put};
use rt_core::accounts::Viewer;
use rt_core::web::{self, null_as_default};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::application::IndexVoteService;
use crate::domain::{Answer, Error, Tallies};

const MAX_REQUEST_BYTES: usize = 1 << 10;

pub struct HttpHandler {
    votes: Arc<IndexVoteService>,
}

impl HttpHandler {
    pub fn new(votes: Arc<IndexVoteService>) -> Self {
        Self { votes }
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/index-votes", get(list))
        .with_state(handler)
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/index-votes/{scope}", put(vote).delete(unvote))
        .with_state(handler)
}

#[derive(Serialize)]
struct TallyView {
    buy: i64,
    rent: i64,
    mine: &'static str,
}

#[derive(Serialize)]
struct ScopesEnvelope {
    scopes: BTreeMap<&'static str, TallyView>,
}

type PathValue = Result<Path<String>, PathRejection>;

fn path_value(path: PathValue) -> String {
    path.map(|Path(value)| value).unwrap_or_default()
}

async fn list(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let result = handler.votes.tallies(viewer.user_id()).await;
    write_scopes("list index votes", result)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct VoteRequest {
    #[serde(deserialize_with = "null_as_default")]
    answer: String,
}

async fn vote(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
    body: Body,
) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: VoteRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let result = handler
        .votes
        .vote(actor, &path_value(path), &request.answer)
        .await;
    write_scopes("vote on index", result)
}

async fn unvote(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let result = handler.votes.unvote(actor, &path_value(path)).await;
    write_scopes("unvote on index", result)
}

fn write_scopes(action: &str, result: Result<Tallies, Error>) -> Response {
    match result {
        Ok(tallies) => {
            let scopes = tallies
                .into_iter()
                .map(|(scope, tally)| {
                    let view = TallyView {
                        buy: tally.buy,
                        rent: tally.rent,
                        mine: tally.mine.map_or("", Answer::as_str),
                    };
                    (scope.as_str(), view)
                })
                .collect();
            web::json(StatusCode::OK, &ScopesEnvelope { scopes })
        }
        Err(Error::Invalid(message)) => web::error(StatusCode::BAD_REQUEST, message),
        Err(error) => {
            tracing::error!(action, error = %error, "Index vote request failed");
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
