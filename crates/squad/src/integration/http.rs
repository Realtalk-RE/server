use std::num::IntErrorKind;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use rt_core::accounts::Viewer;
use rt_core::web::{self, null_as_default, serialize_optional_time, serialize_time};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::application::SquadService;
use crate::domain::{Error, Invite, Person, Pro, Search, SearchResult, Squad};

const MAX_REQUEST_BYTES: usize = 4 << 10;

pub struct HttpHandler {
    squad: Arc<SquadService>,
}

impl HttpHandler {
    pub fn new(squad: Arc<SquadService>) -> Self {
        Self { squad }
    }
}

type Handler = State<Arc<HttpHandler>>;
type PathValue = Result<Path<String>, PathRejection>;

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/squad", get(squad))
        .route("/api/v1/squad/me", get(me).put(save_me).delete(remove_me))
        .route("/api/v1/squad/pros", get(search))
        .route("/api/v1/squad/invites", post(invite))
        .route("/api/v1/squad/invites/{id}", axum::routing::delete(remove))
        .route("/api/v1/squad/invites/{id}/accept", post(accept))
        .route("/api/v1/squad/invites/{id}/decline", post(decline))
        .with_state(handler)
}

#[derive(Serialize)]
struct PersonView {
    id: Uuid,
    name: String,
    role: String,
    market: String,
    avatar_url: String,
}

impl From<Person> for PersonView {
    fn from(person: Person) -> Self {
        Self {
            id: person.id,
            name: person.name,
            role: person.role,
            market: person.market,
            avatar_url: person.avatar_url,
        }
    }
}

#[derive(Serialize)]
struct InviteView {
    id: Uuid,
    status: &'static str,
    #[serde(serialize_with = "serialize_time")]
    created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_optional_time")]
    responded_at: Option<DateTime<Utc>>,
    person: PersonView,
}

impl From<Invite> for InviteView {
    fn from(invite: Invite) -> Self {
        Self {
            id: invite.id,
            status: invite.status.as_str(),
            created_at: invite.created_at,
            responded_at: invite.responded_at,
            person: invite.person.into(),
        }
    }
}

#[derive(Serialize)]
struct SquadView {
    members: Vec<InviteView>,
    sent: Vec<InviteView>,
    received: Vec<InviteView>,
    joined: Vec<InviteView>,
}

fn views(invites: Vec<Invite>) -> Vec<InviteView> {
    invites.into_iter().map(InviteView::from).collect()
}

impl From<Squad> for SquadView {
    fn from(squad: Squad) -> Self {
        Self {
            members: views(squad.members),
            sent: views(squad.sent),
            received: views(squad.received),
            joined: views(squad.joined),
        }
    }
}

#[derive(Serialize)]
struct ProView {
    role: String,
    name: String,
    market: String,
}

#[derive(Serialize)]
struct MeView {
    pro: Option<ProView>,
}

#[derive(Serialize)]
struct InviteRef {
    id: Uuid,
    status: &'static str,
}

#[derive(Serialize)]
struct ResultView {
    #[serde(flatten)]
    person: PersonView,
    invite: Option<InviteRef>,
}

#[derive(Serialize)]
struct ResultsView {
    pros: Vec<ResultView>,
}

impl From<SearchResult> for ResultView {
    fn from(result: SearchResult) -> Self {
        Self {
            person: result.person.into(),
            invite: result.invite.map(|(id, status)| InviteRef {
                id,
                status: status.as_str(),
            }),
        }
    }
}

async fn squad(State(handler): Handler, viewer: Viewer) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    write_squad("read squad", handler.squad.squad(actor).await)
}

async fn me(State(handler): Handler, viewer: Viewer) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    write_me("read pro listing", handler.squad.me(actor).await)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ProRequest {
    #[serde(deserialize_with = "null_as_default")]
    role: String,
    #[serde(deserialize_with = "null_as_default")]
    name: String,
    #[serde(deserialize_with = "null_as_default")]
    market: String,
}

async fn save_me(State(handler): Handler, viewer: Viewer, body: Body) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: ProRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let pro = Pro {
        id: actor,
        role: request.role,
        name: request.name,
        market: request.market,
    };
    write_me("save pro listing", handler.squad.save_me(actor, pro).await)
}

async fn remove_me(State(handler): Handler, viewer: Viewer) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    write_me("remove pro listing", handler.squad.remove_me(actor).await)
}

async fn search(State(handler): Handler, viewer: Viewer, query: RawQuery) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let query = query.0.unwrap_or_default();
    let search = Search {
        role: query_value(&query, "role"),
        words: query_value(&query, "q"),
        limit: atoi(&query_value(&query, "limit")),
    };
    match handler.squad.search(actor, search).await {
        Ok(results) => web::json(
            StatusCode::OK,
            &ResultsView {
                pros: results.into_iter().map(ResultView::from).collect(),
            },
        ),
        Err(error) => squad_error("search pros", error),
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct InviteRequest {
    #[serde(deserialize_with = "null_as_default")]
    pro_id: String,
}

async fn invite(State(handler): Handler, viewer: Viewer, body: Body) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: InviteRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let Ok(pro_id) = Uuid::parse_str(request.pro_id.trim()) else {
        return web::error(StatusCode::BAD_REQUEST, "pro_id must be a member id");
    };
    write_squad(
        "send squad invite",
        handler.squad.invite(actor, pro_id).await,
    )
}

async fn accept(State(handler): Handler, viewer: Viewer, path: PathValue) -> Response {
    let (actor, id) = match actor_and_id(&viewer, path) {
        Ok(pair) => pair,
        Err(response) => return response,
    };
    write_squad("accept squad invite", handler.squad.accept(actor, id).await)
}

async fn decline(State(handler): Handler, viewer: Viewer, path: PathValue) -> Response {
    let (actor, id) = match actor_and_id(&viewer, path) {
        Ok(pair) => pair,
        Err(response) => return response,
    };
    write_squad(
        "decline squad invite",
        handler.squad.decline(actor, id).await,
    )
}

async fn remove(State(handler): Handler, viewer: Viewer, path: PathValue) -> Response {
    let (actor, id) = match actor_and_id(&viewer, path) {
        Ok(pair) => pair,
        Err(response) => return response,
    };
    write_squad("remove squad invite", handler.squad.remove(actor, id).await)
}

fn write_squad(action: &str, result: Result<Squad, Error>) -> Response {
    match result {
        Ok(squad) => web::json(StatusCode::OK, &SquadView::from(squad)),
        Err(error) => squad_error(action, error),
    }
}

fn write_me(action: &str, result: Result<Option<Pro>, Error>) -> Response {
    match result {
        Ok(pro) => web::json(
            StatusCode::OK,
            &MeView {
                pro: pro.map(|pro| ProView {
                    role: pro.role,
                    name: pro.name,
                    market: pro.market,
                }),
            },
        ),
        Err(error) => squad_error(action, error),
    }
}

fn squad_error(action: &str, error: Error) -> Response {
    match error {
        Error::Invalid(message) => web::error(StatusCode::BAD_REQUEST, message),
        Error::NotFound => web::error(StatusCode::NOT_FOUND, "not found"),
        Error::Duplicate | Error::ProfileMissing => {
            web::error(StatusCode::CONFLICT, &error.to_string())
        }
        Error::Store(_) => {
            tracing::error!(action, error = %error, "Squad request failed");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

fn require_actor(viewer: &Viewer) -> Result<Uuid, Response> {
    viewer
        .user_id()
        .ok_or_else(|| web::error(StatusCode::UNAUTHORIZED, "authentication required"))
}

fn actor_and_id(viewer: &Viewer, path: PathValue) -> Result<(Uuid, Uuid), Response> {
    let actor = require_actor(viewer)?;
    let raw = path.map(|Path(value)| value).unwrap_or_default();
    let id = Uuid::parse_str(&raw).map_err(|_| web::error(StatusCode::NOT_FOUND, "not found"))?;
    Ok((actor, id))
}

fn query_value(query: &str, name: &str) -> String {
    query
        .split('&')
        .filter(|pair| !pair.contains(';'))
        .find_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = query_unescape(value)?;
            (query_unescape(key)? == name).then_some(value)
        })
        .unwrap_or_default()
}

fn query_unescape(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let high = char::from(*bytes.get(index + 1)?).to_digit(16)?;
                let low = char::from(*bytes.get(index + 2)?).to_digit(16)?;
                decoded.push(u8::try_from(high * 16 + low).ok()?);
                index += 2;
            }
            b'+' => decoded.push(b' '),
            other => decoded.push(other),
        }
        index += 1;
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}

fn atoi(raw: &str) -> i64 {
    raw.parse::<i64>()
        .unwrap_or_else(|error| match error.kind() {
            IntErrorKind::PosOverflow => i64::MAX,
            _ => 0,
        })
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
