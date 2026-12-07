use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use chrono::{DateTime, SecondsFormat, Utc};
use rt_core::accounts::Viewer;
use rt_core::web::{self, null_as_default};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::application::Service;
use crate::domain::{Answer, Error, NewPoll, Poll, Property};

const MAX_REQUEST_BYTES: usize = 16 << 10;

pub struct HttpHandler {
    polls: Arc<Service>,
}

impl HttpHandler {
    pub fn new(polls: Arc<Service>) -> Self {
        Self { polls }
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/deal-polls", get(list))
        .route("/api/v1/deal-polls/{id}", get(show))
        .with_state(handler)
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/deal-polls", post(create))
        .route("/api/v1/deal-polls/{id}", delete(remove))
        .route("/api/v1/deal-polls/{id}/vote", put(vote).delete(unvote))
        .route("/api/v1/deal-polls/{id}/reason", put(set_reason))
        .with_state(handler)
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PropertyBody {
    #[serde(deserialize_with = "null_as_default")]
    pub listing_id: String,
    #[serde(deserialize_with = "null_as_default")]
    pub image: String,
    #[serde(deserialize_with = "null_as_default")]
    pub image_alt: String,
    #[serde(deserialize_with = "null_as_default")]
    pub price: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub original_price: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub specs: String,
}

#[derive(Serialize)]
struct CountsView {
    buy: i64,
    pass: i64,
    counter: i64,
}

#[derive(Serialize)]
struct ReasonView {
    handle: String,
    avatar_url: String,
    answer: &'static str,
    text: String,
    mine: bool,
}

#[derive(Serialize)]
struct PollView {
    id: Uuid,
    handle: String,
    avatar_url: String,
    verified: bool,
    market: String,
    prompt: String,
    property: PropertyBody,
    created_at: String,
    closes_at: String,
    days_left: i64,
    closed: bool,
    counts: CountsView,
    pick: &'static str,
    my_reason: String,
    reasons: Vec<ReasonView>,
}

#[derive(Serialize)]
struct PollEnvelope {
    poll: PollView,
}

#[derive(Serialize)]
struct PollsEnvelope {
    polls: Vec<PollView>,
}

fn answer_text(answer: Option<Answer>) -> &'static str {
    answer.map_or("", Answer::as_str)
}

fn seconds(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn poll_view(poll: Poll, viewer: Option<Uuid>, now: DateTime<Utc>) -> PollView {
    let counts = poll.counts.without(poll.mine);
    let days_left = poll.days_left(now);
    let closed = poll.closed(now);
    PollView {
        id: poll.id,
        handle: poll.author_handle,
        avatar_url: poll.author_avatar,
        verified: false,
        market: poll.market,
        prompt: poll.prompt,
        property: PropertyBody {
            listing_id: poll.property.listing_id,
            image: poll.property.image,
            image_alt: poll.property.image_alt,
            price: poll.property.price,
            original_price: poll.property.original_price,
            specs: poll.property.specs,
        },
        created_at: seconds(poll.created_at),
        closes_at: seconds(poll.closes_at),
        days_left,
        closed,
        counts: CountsView {
            buy: counts.buy,
            pass: counts.pass,
            counter: counts.counter,
        },
        pick: answer_text(poll.mine),
        my_reason: poll.my_reason,
        reasons: poll
            .reasons
            .into_iter()
            .map(|reason| ReasonView {
                handle: reason.handle,
                avatar_url: reason.avatar_url,
                answer: answer_text(reason.answer),
                text: reason.text,
                mine: viewer == Some(reason.account_id),
            })
            .collect(),
    }
}

type PathValue = Result<Path<String>, PathRejection>;

async fn list(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    RawQuery(query): RawQuery,
) -> Response {
    let viewer = viewer.user_id();
    let query = query.unwrap_or_default();
    let limit = parse_limit(&query_value(&query, "limit"));
    let market = query_value(&query, "market");
    match handler.polls.list(viewer, &market, limit).await {
        Ok(polls) => {
            let now = handler.polls.now();
            let polls = polls
                .into_iter()
                .map(|poll| poll_view(poll, viewer, now))
                .collect();
            web::json(StatusCode::OK, &PollsEnvelope { polls })
        }
        Err(error) => poll_error("list deal polls", error),
    }
}

async fn show(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
) -> Response {
    let viewer = viewer.user_id();
    let id = match path_id(path) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let result = handler.polls.get(viewer, id).await;
    handler.write_poll(StatusCode::OK, "get deal poll", viewer, result)
}

fn property_object<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PropertyBody, D::Error> {
    match Value::deserialize(deserializer)? {
        Value::Null => Ok(PropertyBody::default()),
        value @ Value::Object(_) => serde_json::from_value(value).map_err(D::Error::custom),
        _ => Err(D::Error::custom("property must be an object")),
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CreateRequest {
    #[serde(deserialize_with = "null_as_default")]
    market: String,
    #[serde(deserialize_with = "null_as_default")]
    prompt: String,
    #[serde(deserialize_with = "property_object")]
    property: PropertyBody,
    #[serde(deserialize_with = "null_as_default")]
    days: i64,
}

async fn create(State(handler): State<Arc<HttpHandler>>, viewer: Viewer, body: Body) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: CreateRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let input = NewPoll {
        market: request.market,
        prompt: request.prompt,
        days: request.days,
        property: Property {
            listing_id: request.property.listing_id,
            image: request.property.image,
            image_alt: request.property.image_alt,
            price: request.property.price,
            original_price: request.property.original_price,
            specs: request.property.specs,
        },
    };
    let result = handler.polls.create(actor, input).await;
    handler.write_poll(StatusCode::CREATED, "create deal poll", Some(actor), result)
}

async fn remove(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
) -> Response {
    let (actor, id) = match actor_and_id(&viewer, path) {
        Ok(found) => found,
        Err(response) => return response,
    };
    match handler.polls.delete(actor, id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => poll_error("delete deal poll", error),
    }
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
    let (actor, id) = match actor_and_id(&viewer, path) {
        Ok(found) => found,
        Err(response) => return response,
    };
    let request: VoteRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let result = handler.polls.vote(actor, id, &request.answer).await;
    handler.write_poll(StatusCode::OK, "vote on deal poll", Some(actor), result)
}

async fn unvote(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
) -> Response {
    let (actor, id) = match actor_and_id(&viewer, path) {
        Ok(found) => found,
        Err(response) => return response,
    };
    let result = handler.polls.unvote(actor, id).await;
    handler.write_poll(StatusCode::OK, "unvote deal poll", Some(actor), result)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ReasonRequest {
    #[serde(deserialize_with = "null_as_default")]
    text: String,
}

async fn set_reason(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
    body: Body,
) -> Response {
    let (actor, id) = match actor_and_id(&viewer, path) {
        Ok(found) => found,
        Err(response) => return response,
    };
    let request: ReasonRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let result = handler.polls.set_reason(actor, id, &request.text).await;
    handler.write_poll(StatusCode::OK, "save deal poll reason", Some(actor), result)
}

impl HttpHandler {
    fn write_poll(
        &self,
        status: StatusCode,
        action: &str,
        viewer: Option<Uuid>,
        result: Result<Poll, Error>,
    ) -> Response {
        match result {
            Ok(poll) => {
                let poll = poll_view(poll, viewer, self.polls.now());
                web::json(status, &PollEnvelope { poll })
            }
            Err(error) => poll_error(action, error),
        }
    }
}

fn poll_error(action: &str, error: Error) -> Response {
    match error {
        Error::Invalid(message) => web::error(StatusCode::BAD_REQUEST, message),
        Error::NotFound => web::error(StatusCode::NOT_FOUND, "not found"),
        Error::Closed | Error::NoVote | Error::ProfileMissing => {
            web::error(StatusCode::CONFLICT, &error.to_string())
        }
        Error::Store(_) => {
            tracing::error!(action, error = %error, "Deal poll request failed");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

fn require_actor(viewer: &Viewer) -> Result<Uuid, Response> {
    viewer
        .user_id()
        .ok_or_else(|| web::error(StatusCode::UNAUTHORIZED, "authentication required"))
}

fn path_id(path: PathValue) -> Result<Uuid, Response> {
    path.ok()
        .and_then(|Path(value)| Uuid::parse_str(&value).ok())
        .ok_or_else(|| web::error(StatusCode::NOT_FOUND, "not found"))
}

fn actor_and_id(viewer: &Viewer, path: PathValue) -> Result<(Uuid, Uuid), Response> {
    let actor = require_actor(viewer)?;
    Ok((actor, path_id(path)?))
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

fn parse_limit(value: &str) -> i64 {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return 0;
    }
    value.parse().unwrap_or(if value.starts_with('-') {
        i64::MIN
    } else {
        i64::MAX
    })
}

fn query_value(query: &str, name: &str) -> String {
    query
        .split('&')
        .filter(|pair| !pair.is_empty() && !pair.contains(';'))
        .find_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = unescape_query(value)?;
            (unescape_query(key)? == name).then_some(value)
        })
        .unwrap_or_default()
}

fn unescape_query(value: &str) -> Option<String> {
    let mut bytes = value.bytes();
    let mut decoded = Vec::with_capacity(value.len());
    while let Some(byte) = bytes.next() {
        decoded.push(match byte {
            b'+' => b' ',
            b'%' => {
                let high = char::from(bytes.next()?).to_digit(16)?;
                let low = char::from(bytes.next()?).to_digit(16)?;
                u8::try_from(high * 16 + low).ok()?
            }
            other => other,
        });
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}
