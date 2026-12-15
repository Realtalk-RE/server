use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use chrono::{Datelike, NaiveDate, SecondsFormat};
use rt_core::accounts::Viewer;
use rt_core::web;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::decode::{InputView, read_input};
use crate::application::Service;
use crate::domain::{
    Input, Location, PortfolioError, Property, PublicDoor, PublicTown, Summary, TownVisibility,
};

pub struct HttpHandler {
    portfolio: Arc<Service>,
}

impl HttpHandler {
    pub fn new(portfolio: Arc<Service>) -> Self {
        Self { portfolio }
    }
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/portfolio", get(list).post(add))
        .route("/api/v1/portfolio/{id}", put(edit).delete(remove))
        .route("/api/v1/portfolio/{id}/public", put(share))
        .route("/api/v1/portfolio/{id}/location", put(locate))
        .route("/api/v1/portfolio/town", get(town).put(share_town))
        .with_state(handler)
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/doors/{id}", get(public_door_by_id))
        .route(
            "/api/v1/profiles/{handle}/doors",
            get(public_doors_by_handle),
        )
        .route("/api/v1/profiles/{handle}/town", get(public_town))
        .with_state(handler)
}

const MAX_SHARE_BYTES: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShareBody {
    public: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocationBody {
    latitude: Option<f64>,
    longitude: Option<f64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TownBody {
    visibility: Option<String>,
}

#[derive(Serialize)]
struct TownHomeView {
    id: String,
    name: String,
    market: String,
    #[serde(rename = "type")]
    property_type: String,
    units: i64,
    latitude: Option<f64>,
    longitude: Option<f64>,
}

#[derive(Serialize)]
struct PublicTownView {
    handle: String,
    visibility: &'static str,
    homes: Vec<TownHomeView>,
}

#[derive(Serialize)]
struct PublicDoorView {
    id: String,
    handle: String,
    name: String,
    city: String,
    market: String,
    #[serde(rename = "type")]
    property_type: String,
    units: i64,
    value: i64,
    monthly_rent: i64,
    monthly_cash_flow: i64,
    equity: i64,
    purchased_year: Option<i32>,
}

#[derive(Serialize)]
struct PublicDoorsView {
    doors: Vec<PublicDoorView>,
}

#[derive(Serialize)]
struct HistoryView {
    date: String,
    value: i64,
}

#[derive(Serialize)]
struct PropertyView {
    id: String,
    #[serde(flatten)]
    input: InputView,
    monthly_cash_flow: i64,
    value: i64,
    equity: i64,
    updated_at: String,
    value_as_of: String,
    value_source: &'static str,
    is_public: bool,
    latitude: Option<f64>,
    longitude: Option<f64>,
    history: Vec<HistoryView>,
}

#[derive(Serialize)]
struct SummaryView {
    properties: usize,
    doors: i64,
    markets: usize,
    monthly_rent: i64,
    monthly_cash_flow: i64,
    value: i64,
    equity: i64,
}

#[derive(Serialize)]
struct ListView {
    properties: Vec<PropertyView>,
    summary: SummaryView,
}

#[derive(Serialize)]
struct SingleView {
    property: PropertyView,
}

fn zero_date() -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(1, 1, 1)
}

fn format_date(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    let shaped = value.len() == 10
        && value.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    shaped
        .then(|| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .flatten()
}

fn to_input(view: InputView) -> Result<Input, PortfolioError> {
    let purchased_on = if view.purchased_on.is_empty() {
        None
    } else {
        let date = parse_date(&view.purchased_on).ok_or_else(|| {
            PortfolioError::Invalid("purchased_on must be a date like 2024-03-12".to_string())
        })?;
        Some(date).filter(|date| Some(*date) != zero_date())
    };
    Ok(Input {
        name: view.name,
        address: view.address,
        city: view.city,
        market: view.market,
        property_type: view.property_type,
        units: view.units,
        purchase_price: view.purchase_price,
        current_value: view.current_value,
        loan_balance: view.loan_balance,
        monthly_rent: view.monthly_rent,
        monthly_mortgage: view.monthly_mortgage,
        monthly_expenses: view.monthly_expenses,
        purchased_on,
    })
}

fn property_view(property: Property) -> PropertyView {
    let monthly_cash_flow = property.monthly_cash_flow();
    let value = property.value();
    let equity = property.equity();
    let input = property.input;
    PropertyView {
        id: property.id.to_string(),
        input: InputView {
            name: input.name,
            address: input.address,
            city: input.city,
            market: input.market,
            property_type: input.property_type,
            units: input.units,
            purchase_price: input.purchase_price,
            current_value: input.current_value,
            loan_balance: input.loan_balance,
            monthly_rent: input.monthly_rent,
            monthly_mortgage: input.monthly_mortgage,
            monthly_expenses: input.monthly_expenses,
            purchased_on: input.purchased_on.map(format_date).unwrap_or_default(),
        },
        monthly_cash_flow,
        value,
        equity,
        updated_at: property
            .updated_at
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        value_as_of: property.value_as_of.map(format_date).unwrap_or_default(),
        value_source: property.value_source,
        is_public: property.is_public,
        latitude: property.latitude,
        longitude: property.longitude,
        history: property
            .history
            .into_iter()
            .map(|point| HistoryView {
                date: format_date(point.date),
                value: point.value,
            })
            .collect(),
    }
}

fn summary_view(summary: Summary) -> SummaryView {
    SummaryView {
        properties: summary.properties,
        doors: summary.doors,
        markets: summary.markets,
        monthly_rent: summary.monthly_rent,
        monthly_cash_flow: summary.monthly_cash_flow,
        value: summary.value,
        equity: summary.equity,
    }
}

fn failure(action: &str, error: PortfolioError) -> Response {
    match error {
        PortfolioError::Invalid(_) => web::error(StatusCode::BAD_REQUEST, &error.to_string()),
        PortfolioError::NotFound => not_found(),
        PortfolioError::Store(error) => {
            tracing::error!(action, error = %format!("{error:#}"), "Portfolio request failed");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

fn not_found() -> Response {
    web::error(StatusCode::NOT_FOUND, "not found")
}

fn unauthenticated() -> Response {
    web::error(StatusCode::UNAUTHORIZED, "authentication required")
}

fn property_id(path: Result<Path<String>, PathRejection>) -> Option<Uuid> {
    path.ok().and_then(|Path(id)| Uuid::parse_str(&id).ok())
}

async fn submitted(action: &str, headers: &HeaderMap, body: Body) -> Result<Input, Response> {
    let view = read_input(headers, body)
        .await
        .map_err(|(status, message)| web::error(status, &message))?;
    to_input(view).map_err(|error| failure(action, error))
}

async fn list(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    match handler.portfolio.list(owner).await {
        Ok((properties, summary)) => {
            let view = ListView {
                properties: properties.into_iter().map(property_view).collect(),
                summary: summary_view(summary),
            };
            let mut response = web::json(StatusCode::OK, &view);
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => failure("list", error),
    }
}

fn saved(status: StatusCode, action: &str, result: Result<Property, PortfolioError>) -> Response {
    match result {
        Ok(property) => web::json(
            status,
            &SingleView {
                property: property_view(property),
            },
        ),
        Err(error) => failure(action, error),
    }
}

async fn add(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    match submitted("add", &headers, body).await {
        Ok(input) => saved(
            StatusCode::CREATED,
            "add",
            handler.portfolio.add(owner, input).await,
        ),
        Err(response) => response,
    }
}

async fn edit(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    let Some(id) = property_id(path) else {
        return not_found();
    };
    match submitted("edit", &headers, body).await {
        Ok(input) => saved(
            StatusCode::OK,
            "edit",
            handler.portfolio.edit(owner, id, input).await,
        ),
        Err(response) => response,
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
    let Some(id) = property_id(path) else {
        return not_found();
    };
    match handler.portfolio.remove(owner, id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failure("remove", error),
    }
}

fn public_door_view(door: PublicDoor) -> PublicDoorView {
    let property = door.property;
    PublicDoorView {
        id: property.id.to_string(),
        handle: door.handle,
        monthly_cash_flow: property.monthly_cash_flow(),
        value: property.value(),
        equity: property.equity(),
        purchased_year: property.input.purchased_on.map(|date| date.year()),
        name: property.input.name,
        city: property.input.city,
        market: property.input.market,
        property_type: property.input.property_type,
        units: property.input.units,
        monthly_rent: property.input.monthly_rent,
    }
}

fn cached(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=60"),
    );
    response
}

async fn share(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: Result<Path<String>, PathRejection>,
    body: Body,
) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    let Some(id) = property_id(path) else {
        return not_found();
    };
    let share: ShareBody = match web::read_json(body, MAX_SHARE_BYTES).await {
        Ok(share) => share,
        Err(error) => return web::error(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    match handler.portfolio.set_public(owner, id, share.public).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failure("share", error),
    }
}

async fn public_door_by_id(
    State(handler): State<Arc<HttpHandler>>,
    path: Result<Path<String>, PathRejection>,
) -> Response {
    let Some(id) = property_id(path) else {
        return not_found();
    };
    match handler.portfolio.public_door(id).await {
        Ok(door) => cached(web::json(StatusCode::OK, &public_door_view(door))),
        Err(error) => failure("public door", error),
    }
}

async fn public_doors_by_handle(
    State(handler): State<Arc<HttpHandler>>,
    path: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(handle)) = path else {
        return not_found();
    };
    match handler.portfolio.public_doors(&handle, None).await {
        Ok(doors) => cached(web::json(
            StatusCode::OK,
            &PublicDoorsView {
                doors: doors.into_iter().map(public_door_view).collect(),
            },
        )),
        Err(error) => failure("public doors", error),
    }
}

fn public_town_view(town: PublicTown) -> PublicTownView {
    PublicTownView {
        handle: town.handle,
        visibility: town.visibility.as_str(),
        homes: town
            .homes
            .into_iter()
            .map(|home| TownHomeView {
                id: home.id.to_string(),
                name: home.name,
                market: home.market,
                property_type: home.property_type,
                units: home.units,
                latitude: home.location.map(|spot| spot.latitude),
                longitude: home.location.map(|spot| spot.longitude),
            })
            .collect(),
    }
}

async fn locate(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: Result<Path<String>, PathRejection>,
    body: Body,
) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    let Some(id) = property_id(path) else {
        return not_found();
    };
    let spot: LocationBody = match web::read_json(body, MAX_SHARE_BYTES).await {
        Ok(spot) => spot,
        Err(error) => return web::error(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    let location = match (spot.latitude, spot.longitude) {
        (Some(latitude), Some(longitude)) => match Location::new(latitude, longitude) {
            Ok(location) => Some(location),
            Err(error) => return failure("locate", error),
        },
        (None, None) => None,
        _ => {
            return web::error(
                StatusCode::BAD_REQUEST,
                "latitude and longitude must be sent together",
            );
        }
    };
    match handler.portfolio.set_location(owner, id, location).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failure("locate", error),
    }
}

async fn town(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    match handler.portfolio.town_visibility(owner).await {
        Ok(visibility) => {
            let mut response = web::json(
                StatusCode::OK,
                &TownBody {
                    visibility: visibility.map(|visibility| visibility.as_str().to_string()),
                },
            );
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => failure("town", error),
    }
}

async fn share_town(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    body: Body,
) -> Response {
    let Some(owner) = viewer.user_id() else {
        return unauthenticated();
    };
    let town: TownBody = match web::read_json(body, MAX_SHARE_BYTES).await {
        Ok(town) => town,
        Err(error) => return web::error(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    let visibility = match town.visibility.as_deref().map(TownVisibility::parse) {
        Some(Ok(visibility)) => Some(visibility),
        Some(Err(error)) => return failure("share town", error),
        None => None,
    };
    match handler
        .portfolio
        .set_town_visibility(owner, visibility)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failure("share town", error),
    }
}

async fn public_town(
    State(handler): State<Arc<HttpHandler>>,
    path: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(handle)) = path else {
        return not_found();
    };
    match handler.portfolio.public_town(&handle).await {
        Ok(town) => cached(web::json(StatusCode::OK, &public_town_view(town))),
        Err(error) => failure("public town", error),
    }
}
