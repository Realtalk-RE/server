use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, RawQuery, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use chrono::{DateTime, SecondsFormat, Utc};
use rt_core::accounts::Viewer;
use rt_core::web::{self, null_as_default};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use uuid::Uuid;

use crate::application::Service;
use crate::domain::{
    Error, Line, MIN_REPORTS, Manager, NewManager, NewReview, NewSharedDeal, Ratings, Review,
    SERVICES, SharedDeal, service_label,
};

const MAX_REQUEST_BYTES: usize = 16 << 10;
const AGGREGATE_CACHE: &str = "public, max-age=300";

pub struct HttpHandler {
    landlord: Arc<Service>,
}

impl HttpHandler {
    pub fn new(landlord: Arc<Service>) -> Self {
        Self { landlord }
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/prices", get(price_zips))
        .route("/api/v1/prices/{zip}", get(prices))
        .route("/api/v1/shared-deals/{token}", get(shared_deal))
        .with_state(handler)
}

pub fn optional_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/managers", get(list_managers))
        .with_state(handler)
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/managers", post(add_manager))
        .route(
            "/api/v1/managers/{id}/review",
            put(save_review).delete(delete_review),
        )
        .route("/api/v1/prices", post(report_price))
        .route("/api/v1/prices/reports/{id}", delete(delete_price_report))
        .route("/api/v1/shared-deals", post(share_deal))
        .route("/api/v1/shared-deals/{token}", delete(unshare_deal))
        .with_state(handler)
}

fn go_float<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn seconds(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[derive(Serialize)]
struct RatingsView {
    #[serde(serialize_with = "go_float")]
    pays_on_time: f64,
    #[serde(serialize_with = "go_float")]
    no_surprise_fees: f64,
    #[serde(serialize_with = "go_float")]
    answers_fast: f64,
    #[serde(serialize_with = "go_float")]
    good_tenants: f64,
}

#[derive(Serialize)]
struct ReviewView {
    handle: String,
    avatar_url: String,
    ratings: RatingsView,
    doors: i64,
    months: i64,
    late_months: i64,
    body: String,
    updated_at: String,
}

#[derive(Serialize)]
struct ManagerView {
    id: Uuid,
    market: String,
    name: String,
    area: String,
    fees: String,
    reviews: i64,
    #[serde(serialize_with = "go_float")]
    overall: f64,
    ratings: RatingsView,
    months: i64,
    late_months: i64,
    featured: Option<ReviewView>,
    mine: Option<ReviewView>,
}

fn ratings_view(ratings: Ratings) -> RatingsView {
    RatingsView {
        pays_on_time: round1(ratings.pays_on_time),
        no_surprise_fees: round1(ratings.no_surprise_fees),
        answers_fast: round1(ratings.answers_fast),
        good_tenants: round1(ratings.good_tenants),
    }
}

fn review_view(review: Review) -> ReviewView {
    ReviewView {
        handle: review.handle,
        avatar_url: review.avatar_url,
        ratings: ratings_view(review.ratings),
        doors: review.doors,
        months: review.months,
        late_months: review.late_months,
        body: review.body,
        updated_at: seconds(review.updated_at),
    }
}

fn manager_view(manager: Manager) -> ManagerView {
    let overall = if manager.reviews > 0 {
        round1(manager.ratings.overall())
    } else {
        0.0
    };
    ManagerView {
        id: manager.id,
        market: manager.market,
        name: manager.name,
        area: manager.area,
        fees: manager.fees,
        reviews: manager.reviews,
        overall,
        ratings: ratings_view(manager.ratings),
        months: manager.months,
        late_months: manager.late_months,
        featured: manager.featured.map(review_view),
        mine: manager.mine.map(review_view),
    }
}

#[derive(Serialize)]
struct ManagersEnvelope {
    managers: Vec<ManagerView>,
}

#[derive(Serialize)]
struct ManagerEnvelope {
    manager: ManagerView,
}

fn write_manager(status: StatusCode, action: &str, result: Result<Manager, Error>) -> Response {
    match result {
        Ok(manager) => web::json(
            status,
            &ManagerEnvelope {
                manager: manager_view(manager),
            },
        ),
        Err(error) => landlord_error(action, error),
    }
}

type PathValue = Result<Path<String>, PathRejection>;

fn path_value(path: PathValue) -> String {
    path.map(|Path(value)| value).unwrap_or_default()
}

async fn list_managers(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    RawQuery(query): RawQuery,
) -> Response {
    let market = query_value(&query.unwrap_or_default(), "market");
    match handler.landlord.managers(viewer.user_id(), &market).await {
        Ok(managers) => web::json(
            StatusCode::OK,
            &ManagersEnvelope {
                managers: managers.into_iter().map(manager_view).collect(),
            },
        ),
        Err(error) => landlord_error("list managers", error),
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ManagerRequest {
    #[serde(deserialize_with = "null_as_default")]
    market: String,
    #[serde(deserialize_with = "null_as_default")]
    name: String,
    #[serde(deserialize_with = "null_as_default")]
    area: String,
    #[serde(deserialize_with = "null_as_default")]
    fees: String,
}

async fn add_manager(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    body: Body,
) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: ManagerRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let input = NewManager {
        market: request.market,
        name: request.name,
        area: request.area,
        fees: request.fees,
    };
    let result = handler.landlord.add_manager(actor, input).await;
    write_manager(StatusCode::CREATED, "add manager", result)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ReviewRequest {
    #[serde(deserialize_with = "null_as_default")]
    pays_on_time: i64,
    #[serde(deserialize_with = "null_as_default")]
    no_surprise_fees: i64,
    #[serde(deserialize_with = "null_as_default")]
    answers_fast: i64,
    #[serde(deserialize_with = "null_as_default")]
    good_tenants: i64,
    #[serde(deserialize_with = "null_as_default")]
    doors: i64,
    #[serde(deserialize_with = "null_as_default")]
    months: i64,
    #[serde(deserialize_with = "null_as_default")]
    late_months: i64,
    #[serde(deserialize_with = "null_as_default")]
    body: String,
}

async fn save_review(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
    body: Body,
) -> Response {
    let (actor, id) = match actor_and_id(&viewer, path) {
        Ok(found) => found,
        Err(response) => return response,
    };
    let request: ReviewRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let input = NewReview {
        pays_on_time: request.pays_on_time,
        no_surprise_fees: request.no_surprise_fees,
        answers_fast: request.answers_fast,
        good_tenants: request.good_tenants,
        doors: request.doors,
        months: request.months,
        late_months: request.late_months,
        body: request.body,
    };
    let result = handler.landlord.review(actor, id, input).await;
    write_manager(StatusCode::OK, "save review", result)
}

async fn delete_review(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
) -> Response {
    let (actor, id) = match actor_and_id(&viewer, path) {
        Ok(found) => found,
        Err(response) => return response,
    };
    let result = handler.landlord.delete_review(actor, id).await;
    write_manager(StatusCode::OK, "delete review", result)
}

#[derive(Serialize)]
struct ServiceView {
    id: &'static str,
    label: &'static str,
}

#[derive(Serialize)]
struct ZipView {
    zip: String,
    services: i64,
}

#[derive(Serialize)]
struct ZipsEnvelope {
    min_reports: i32,
    services: Vec<ServiceView>,
    zips: Vec<ZipView>,
}

fn cached<T: Serialize>(body: &T) -> Response {
    (
        [(header::CACHE_CONTROL, AGGREGATE_CACHE)],
        web::json(StatusCode::OK, body),
    )
        .into_response()
}

async fn price_zips(State(handler): State<Arc<HttpHandler>>) -> Response {
    match handler.landlord.price_zips().await {
        Ok(zips) => cached(&ZipsEnvelope {
            min_reports: MIN_REPORTS,
            services: SERVICES
                .iter()
                .map(|service| ServiceView {
                    id: service.id,
                    label: service.label,
                })
                .collect(),
            zips: zips
                .into_iter()
                .map(|zip| ZipView {
                    zip: zip.zip,
                    services: zip.services,
                })
                .collect(),
        }),
        Err(error) => landlord_error("price zips", error),
    }
}

#[derive(Serialize)]
struct LineView {
    service: String,
    label: &'static str,
    median: i64,
    low: i64,
    high: i64,
    reports: i64,
}

#[derive(Serialize)]
struct PricesEnvelope {
    as_of: String,
    min_reports: i32,
    prices: Vec<LineView>,
    zip: String,
}

async fn prices(State(handler): State<Arc<HttpHandler>>, path: PathValue) -> Response {
    let zip = path_value(path);
    match handler.landlord.prices(&zip).await {
        Ok(lines) => {
            let as_of = lines
                .iter()
                .filter_map(|line| line.latest)
                .max()
                .map(|latest| latest.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
            let prices = lines
                .into_iter()
                .map(|line| LineView {
                    label: service_label(&line.service),
                    service: line.service,
                    median: line.median,
                    low: line.low,
                    high: line.high,
                    reports: line.reports,
                })
                .collect();
            cached(&PricesEnvelope {
                as_of,
                min_reports: MIN_REPORTS,
                prices,
                zip,
            })
        }
        Err(error) => landlord_error("prices", error),
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PriceRequest {
    #[serde(deserialize_with = "null_as_default")]
    zip: String,
    #[serde(deserialize_with = "null_as_default")]
    service: String,
    #[serde(deserialize_with = "null_as_default")]
    amount: i64,
    #[serde(deserialize_with = "null_as_default")]
    paid_on: String,
}

async fn report_price(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    body: Body,
) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: PriceRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let result = handler
        .landlord
        .report_price(
            actor,
            &request.zip,
            &request.service,
            request.amount,
            &request.paid_on,
        )
        .await;
    match result {
        Ok(id) => (
            StatusCode::NO_CONTENT,
            [(header::LOCATION, format!("/api/v1/prices/reports/{id}"))],
        )
            .into_response(),
        Err(error) => landlord_error("report price", error),
    }
}

async fn delete_price_report(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let result = handler
        .landlord
        .delete_price_report(actor, &path_value(path))
        .await;
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => landlord_error("delete price report", error),
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct LineBody {
    #[serde(deserialize_with = "null_as_default")]
    label: String,
    #[serde(deserialize_with = "null_as_default")]
    value: String,
}

fn line_objects<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<LineBody>, D::Error> {
    Option::<Vec<Value>>::deserialize(deserializer)?
        .unwrap_or_default()
        .into_iter()
        .map(|value| match value {
            Value::Null => Ok(LineBody::default()),
            Value::Object(_) => serde_json::from_value(value).map_err(D::Error::custom),
            _ => Err(D::Error::custom("breakdown lines must be objects")),
        })
        .collect()
}

#[derive(Serialize)]
struct SharedDealView {
    sender_name: String,
    phone: String,
    image: String,
    image_alt: String,
    statement: String,
    breakdown: Vec<LineBody>,
    caption: String,
    expires_at: String,
}

fn shared_deal_view(deal: SharedDeal) -> SharedDealView {
    SharedDealView {
        sender_name: deal.sender_name,
        phone: deal.phone,
        image: deal.image,
        image_alt: deal.image_alt,
        statement: deal.statement,
        breakdown: deal
            .breakdown
            .into_iter()
            .map(|line| LineBody {
                label: line.label,
                value: line.value,
            })
            .collect(),
        caption: deal.caption,
        expires_at: seconds(deal.expires_at),
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ShareRequest {
    #[serde(deserialize_with = "null_as_default")]
    sender_name: String,
    #[serde(deserialize_with = "null_as_default")]
    phone: String,
    #[serde(deserialize_with = "null_as_default")]
    image: String,
    #[serde(deserialize_with = "null_as_default")]
    image_alt: String,
    #[serde(deserialize_with = "null_as_default")]
    statement: String,
    #[serde(deserialize_with = "line_objects")]
    breakdown: Vec<LineBody>,
    #[serde(deserialize_with = "null_as_default")]
    caption: String,
}

#[derive(Serialize)]
struct CreatedDealEnvelope {
    deal: SharedDealView,
    path: String,
    token: String,
}

async fn share_deal(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    body: Body,
) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: ShareRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let input = NewSharedDeal {
        sender_name: request.sender_name,
        phone: request.phone,
        image: request.image,
        image_alt: request.image_alt,
        statement: request.statement,
        breakdown: request
            .breakdown
            .into_iter()
            .map(|line| Line {
                label: line.label,
                value: line.value,
            })
            .collect(),
        caption: request.caption,
    };
    match handler.landlord.share_deal(actor, input).await {
        Ok(deal) => web::json(
            StatusCode::CREATED,
            &CreatedDealEnvelope {
                path: format!("/share/{}", deal.token),
                token: deal.token.clone(),
                deal: shared_deal_view(deal),
            },
        ),
        Err(error) => landlord_error("share deal", error),
    }
}

#[derive(Serialize)]
struct DealEnvelope {
    deal: SharedDealView,
}

async fn shared_deal(State(handler): State<Arc<HttpHandler>>, path: PathValue) -> Response {
    match handler.landlord.shared_deal(&path_value(path)).await {
        Ok(deal) => (
            [
                (header::CACHE_CONTROL.as_str(), "private, no-store"),
                ("x-robots-tag", "noindex"),
            ],
            web::json(
                StatusCode::OK,
                &DealEnvelope {
                    deal: shared_deal_view(deal),
                },
            ),
        )
            .into_response(),
        Err(error) => landlord_error("shared deal", error),
    }
}

async fn unshare_deal(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let result = handler
        .landlord
        .unshare_deal(actor, &path_value(path))
        .await;
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => landlord_error("unshare deal", error),
    }
}

fn landlord_error(action: &str, error: Error) -> Response {
    match error {
        Error::Invalid(message) => web::error(StatusCode::BAD_REQUEST, message),
        Error::NotFound => web::error(StatusCode::NOT_FOUND, "not found"),
        Error::Duplicate | Error::ProfileMissing => {
            web::error(StatusCode::CONFLICT, &error.to_string())
        }
        Error::Store(_) => {
            tracing::error!(action, error = %error, "Landlord request failed");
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
    let id = Uuid::parse_str(&path_value(path))
        .map_err(|_| web::error(StatusCode::NOT_FOUND, "not found"))?;
    Ok((actor, id))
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
