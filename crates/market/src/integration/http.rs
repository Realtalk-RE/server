use std::num::IntErrorKind;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use chrono::{DateTime, Utc};
use rt_core::web;
use serde::{Serialize, Serializer};
use serde_json::value::RawValue;

use crate::application::{LayerService, ProfileService, RentTrender};
use crate::domain::{
    AREA_MAX_RADIUS, AREA_MIN_RADIUS, AreaSummary, CENSUS_SOURCE, CENSUS_SOURCE_URL,
    LAYER_AREA_METERS, LAYER_GRID, Layer, MarketError, PLACE_QUERY_MAX, Profile, RegionTrend,
    RentTrend, VIEWPORT_DEFAULT_GRID, VIEWPORT_MAX_GRID, VIEWPORT_MAX_SPAN, VIEWPORT_MIN_GRID,
    VIEWPORT_MIN_SPAN, parse_code,
};

const FLOOD_WAIT: Duration = Duration::from_secs(8);
const CRIME_WAIT: Duration = Duration::from_secs(10);
const CACHE_HOUR: &str = "public, max-age=3600";
const NO_STORE: &str = "no-store";
const ZILLOW_RESEARCH_URL: &str = "https://www.zillow.com/research/data/";

pub struct HttpHandler {
    market: Arc<dyn RentTrender>,
}

impl HttpHandler {
    pub fn new(market: Arc<dyn RentTrender>) -> Self {
        Self { market }
    }
}

pub struct LayerHandler {
    layers: Arc<LayerService>,
}

impl LayerHandler {
    pub fn new(layers: Arc<LayerService>) -> Self {
        Self { layers }
    }
}

pub struct ProfileHandler {
    profiles: Arc<ProfileService>,
}

impl ProfileHandler {
    pub fn new(profiles: Arc<ProfileService>) -> Self {
        Self { profiles }
    }
}

pub fn public_routes(
    rents: Arc<HttpHandler>,
    layers: Arc<LayerHandler>,
    profiles: Arc<ProfileHandler>,
) -> Router {
    let rent_routes = Router::new()
        .route("/api/v1/markets/{code}/rent", get(rent))
        .route("/api/v1/rents", get(place_rent))
        .with_state(rents);
    let layer_routes = Router::new()
        .route("/api/v1/markets/{code}/layers", get(market_layers))
        .route("/api/v1/map/layers", get(viewport))
        .route("/api/v1/map/area", get(area))
        .route("/api/v1/map/places", get(places))
        .with_state(layers);
    let profile_routes = Router::new()
        .route("/api/v1/markets", get(list_profiles))
        .route("/api/v1/markets/{code}", get(get_profile))
        .with_state(profiles);
    rent_routes.merge(layer_routes).merge(profile_routes)
}

#[derive(Debug, Clone, Copy)]
struct GoFloat(f64);

impl Serialize for GoFloat {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = self.0;
        if !value.is_finite() {
            return Err(serde::ser::Error::custom("unsupported float value"));
        }
        let size = value.abs();
        let text = if size != 0.0 && !(1e-6..1e21).contains(&size) {
            let text = format!("{value:e}");
            if text.contains("e-") {
                text
            } else {
                text.replace('e', "e+")
            }
        } else {
            format!("{value}")
        };
        RawValue::from_string(text)
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

fn cached(mut response: Response, policy: &'static str) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    response
}

fn unknown_market() -> Response {
    web::error(StatusCode::NOT_FOUND, "unknown market")
}

fn path_code(path: Result<Path<String>, PathRejection>) -> String {
    path.map(|Path(code)| code).unwrap_or_default()
}

fn month(at: DateTime<Utc>) -> String {
    at.format("%Y-%m").to_string()
}

fn unescape(value: &str) -> Option<String> {
    let mut bytes = value.bytes();
    let mut decoded = Vec::with_capacity(value.len());
    while let Some(byte) = bytes.next() {
        decoded.push(match byte {
            b'+' => b' ',
            b'%' => {
                let high = char::from(bytes.next()?).to_digit(16)?;
                let low = char::from(bytes.next()?).to_digit(16)?;
                (high * 16 + low) as u8
            }
            other => other,
        });
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}

fn query_value(query: Option<&str>, name: &str) -> String {
    query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty() && !pair.contains(';'))
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((unescape(key)?, unescape(value)?))
        })
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
        .unwrap_or_default()
}

fn requested_months(raw: &str) -> i64 {
    raw.parse::<i64>()
        .unwrap_or_else(|error| match error.kind() {
            IntErrorKind::PosOverflow => i64::MAX,
            IntErrorKind::NegOverflow => i64::MIN,
            _ => 0,
        })
}

#[derive(Serialize)]
struct PointView {
    month: String,
    value: GoFloat,
}

#[derive(Serialize)]
struct RentTrendView {
    market: &'static str,
    name: &'static str,
    metric: &'static str,
    source: &'static str,
    source_url: &'static str,
    points: Vec<PointView>,
}

fn rent_trend_view(trend: &RentTrend) -> RentTrendView {
    RentTrendView {
        market: trend.market.code,
        name: trend.market.name,
        metric: "Median rent",
        source: "Zillow Observed Rent Index",
        source_url: ZILLOW_RESEARCH_URL,
        points: trend
            .points
            .iter()
            .map(|point| PointView {
                month: month(point.month),
                value: GoFloat(point.value.round()),
            })
            .collect(),
    }
}

#[derive(Serialize)]
struct RegionTrendView {
    market: String,
    name: String,
    metric: &'static str,
    source: &'static str,
    source_url: &'static str,
    points: Vec<PointView>,
}

fn region_trend_view(trend: &RegionTrend) -> RegionTrendView {
    let name = trend
        .region
        .rsplit_once(", ")
        .map_or(trend.region.as_str(), |(city, _)| city);
    RegionTrendView {
        market: trend.region.clone(),
        name: name.to_string(),
        metric: "Median rent",
        source: "Zillow Observed Rent Index",
        source_url: ZILLOW_RESEARCH_URL,
        points: trend
            .points
            .iter()
            .map(|point| PointView {
                month: month(point.month),
                value: GoFloat(point.value.round()),
            })
            .collect(),
    }
}

async fn place_rent(
    State(handler): State<Arc<HttpHandler>>,
    RawQuery(query): RawQuery,
) -> Response {
    let place = query_value(query.as_deref(), "place");
    if place.trim().is_empty() {
        return web::error(StatusCode::BAD_REQUEST, "place is required");
    }
    let months = requested_months(&query_value(query.as_deref(), "months"));
    match handler.market.region_trend(&place, months).await {
        Ok(trend) => cached(
            web::json(StatusCode::OK, &region_trend_view(&trend)),
            CACHE_HOUR,
        ),
        Err(MarketError::UnknownMarket) => {
            web::error(StatusCode::NOT_FOUND, "no rent data for that place")
        }
        Err(MarketError::NoData) => web::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "market data is not available right now",
        ),
        Err(error) => {
            tracing::error!(%place, %error, "Place rent trend");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not load market data",
            )
        }
    }
}

async fn rent(
    State(handler): State<Arc<HttpHandler>>,
    path: Result<Path<String>, PathRejection>,
    RawQuery(query): RawQuery,
) -> Response {
    let Ok(market) = parse_code(&path_code(path)) else {
        return unknown_market();
    };
    let months = requested_months(&query_value(query.as_deref(), "months"));
    match handler.market.rent_trend(market, months).await {
        Ok(trend) => cached(
            web::json(StatusCode::OK, &rent_trend_view(&trend)),
            CACHE_HOUR,
        ),
        Err(MarketError::NoData) => web::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "market data is not available right now",
        ),
        Err(error) => {
            tracing::error!(market = market.code, %error, "Rent trend");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not load market data",
            )
        }
    }
}

#[derive(Serialize)]
struct LayerView {
    id: &'static str,
    label: &'static str,
    kind: &'static str,
    low: GoFloat,
    high: GoFloat,
    values: Vec<Vec<GoFloat>>,
    source: &'static str,
    source_url: &'static str,
    as_of: String,
    zips: usize,
}

fn layer_view(layer: Layer) -> LayerView {
    LayerView {
        id: layer.id,
        label: layer.label,
        kind: layer.kind.as_str(),
        low: GoFloat((layer.low * 10.0).round() / 10.0),
        high: GoFloat((layer.high * 10.0).round() / 10.0),
        values: layer
            .values
            .into_iter()
            .map(|row| row.into_iter().map(GoFloat).collect())
            .collect(),
        source: layer.source,
        source_url: layer.source_url,
        as_of: layer.as_of.map(month).unwrap_or_default(),
        zips: layer.zips,
    }
}

#[derive(Serialize)]
struct Center {
    latitude: GoFloat,
    longitude: GoFloat,
}

#[derive(Serialize)]
struct MarketLayersView {
    area_meters: GoFloat,
    center: Center,
    grid: usize,
    layers: Vec<LayerView>,
    market: &'static str,
}

#[derive(Serialize)]
struct ViewportView {
    center: Center,
    grid: usize,
    layers: Vec<LayerView>,
    span_meters: GoFloat,
}

async fn market_layers(
    State(handler): State<Arc<LayerHandler>>,
    path: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(market) = parse_code(&path_code(path)) else {
        return unknown_market();
    };
    let layers: Vec<LayerView> = handler
        .layers
        .layers(market)
        .into_iter()
        .map(layer_view)
        .collect();
    let policy = if layers.is_empty() {
        NO_STORE
    } else {
        CACHE_HOUR
    };
    let view = MarketLayersView {
        area_meters: GoFloat(LAYER_AREA_METERS),
        center: Center {
            latitude: GoFloat(market.latitude),
            longitude: GoFloat(market.longitude),
        },
        grid: LAYER_GRID,
        layers,
        market: market.code,
    };
    cached(web::json(StatusCode::OK, &view), policy)
}

fn parse_bounded(raw: &str, low: f64, high: f64) -> Option<f64> {
    raw.parse::<f64>()
        .ok()
        .filter(|value| (low..=high).contains(value))
}

async fn viewport(State(handler): State<Arc<LayerHandler>>, RawQuery(query): RawQuery) -> Response {
    let value = |name| query_value(query.as_deref(), name);
    let latitude = parse_bounded(&value("lat"), -90.0, 90.0);
    let longitude = parse_bounded(&value("lon"), -180.0, 180.0);
    let span = parse_bounded(&value("span"), VIEWPORT_MIN_SPAN, VIEWPORT_MAX_SPAN);
    let raw_grid = value("grid");
    let grid = if raw_grid.is_empty() {
        Some(VIEWPORT_DEFAULT_GRID)
    } else {
        raw_grid
            .parse::<i64>()
            .ok()
            .filter(|grid| (VIEWPORT_MIN_GRID..=VIEWPORT_MAX_GRID).contains(grid))
    };
    let Some(grid) = grid else {
        return web::error(StatusCode::BAD_REQUEST, "grid must be between 8 and 64");
    };
    let grid = grid as usize;
    let (Some(latitude), Some(longitude), Some(span)) = (latitude, longitude, span) else {
        return web::error(
            StatusCode::BAD_REQUEST,
            "lat, lon and span (meters, 1000 to 200000) are required",
        );
    };

    let service = &handler.layers;
    let mut layers = service.layers_in(latitude, longitude, span, grid);
    layers.extend(
        service
            .flood_layer(latitude, longitude, span, grid, FLOOD_WAIT)
            .await,
    );
    layers.extend(service.school_layer(latitude, longitude, span, grid));
    let (crime, crime_complete) = service
        .crime_layer(latitude, longitude, span, grid, CRIME_WAIT)
        .await;
    layers.extend(crime);
    let layers: Vec<LayerView> = layers.into_iter().map(layer_view).collect();
    let policy = if !layers.is_empty() && crime_complete {
        CACHE_HOUR
    } else {
        NO_STORE
    };
    let view = ViewportView {
        center: Center {
            latitude: GoFloat(latitude),
            longitude: GoFloat(longitude),
        },
        grid,
        layers,
        span_meters: GoFloat(span),
    };
    cached(web::json(StatusCode::OK, &view), policy)
}

#[derive(Serialize)]
struct PlaceHit {
    name: String,
    state: String,
    latitude: GoFloat,
    longitude: GoFloat,
}

#[derive(Serialize)]
struct PlacesView {
    places: Vec<PlaceHit>,
}

async fn places(State(handler): State<Arc<LayerHandler>>, RawQuery(query): RawQuery) -> Response {
    let text = query_value(query.as_deref(), "q");
    if text.chars().count() > PLACE_QUERY_MAX {
        return web::error(StatusCode::BAD_REQUEST, "q is too long");
    }
    let places = handler
        .layers
        .find_places(&text)
        .into_iter()
        .map(|place| PlaceHit {
            name: place.name,
            state: place.state,
            latitude: GoFloat(place.latitude),
            longitude: GoFloat(place.longitude),
        })
        .collect();
    cached(
        web::json(StatusCode::OK, &PlacesView { places }),
        CACHE_HOUR,
    )
}

#[derive(Serialize)]
struct AgeView {
    label: &'static str,
    people: i64,
    percent: GoFloat,
}

#[derive(Serialize)]
struct AreaView {
    people: i64,
    people_per_acre: GoFloat,
    median_rent: Option<i64>,
    median_home_value: Option<i64>,
    median_income: Option<i64>,
    median_age: Option<GoFloat>,
    renter_percent: Option<GoFloat>,
    vacancy_percent: Option<GoFloat>,
    ages: Vec<AgeView>,
    tracts: usize,
    approximate: bool,
    source: &'static str,
    source_url: &'static str,
}

fn rounded(value: Option<f64>) -> Option<i64> {
    value.map(|v| v.round() as i64)
}

fn tenth(value: Option<f64>) -> Option<GoFloat> {
    value.map(|v| GoFloat((v * 10.0).round() / 10.0))
}

fn area_view(summary: AreaSummary) -> AreaView {
    AreaView {
        people: summary.people.round() as i64,
        people_per_acre: GoFloat((summary.people_per_acre * 10.0).round() / 10.0),
        median_rent: rounded(summary.median_rent),
        median_home_value: rounded(summary.median_value),
        median_income: rounded(summary.median_income),
        median_age: tenth(summary.median_age),
        renter_percent: tenth(summary.renter_percent),
        vacancy_percent: tenth(summary.vacancy_percent),
        ages: summary
            .ages
            .into_iter()
            .map(|age| AgeView {
                label: age.label,
                people: age.people.round() as i64,
                percent: GoFloat((age.percent * 10.0).round() / 10.0),
            })
            .collect(),
        tracts: summary.tracts,
        approximate: summary.approximate,
        source: CENSUS_SOURCE,
        source_url: CENSUS_SOURCE_URL,
    }
}

async fn area(State(handler): State<Arc<LayerHandler>>, RawQuery(query): RawQuery) -> Response {
    let value = |name| query_value(query.as_deref(), name);
    let latitude = parse_bounded(&value("lat"), -90.0, 90.0);
    let longitude = parse_bounded(&value("lon"), -180.0, 180.0);
    let radius = parse_bounded(&value("radius"), AREA_MIN_RADIUS, AREA_MAX_RADIUS);
    let (Some(latitude), Some(longitude), Some(radius)) = (latitude, longitude, radius) else {
        return web::error(
            StatusCode::BAD_REQUEST,
            "lat, lon and radius (meters, 100 to 8000) are required",
        );
    };
    match handler.layers.area_summary(latitude, longitude, radius) {
        Some(summary) => cached(web::json(StatusCode::OK, &area_view(summary)), CACHE_HOUR),
        None => web::error(StatusCode::NOT_FOUND, "no census data near this place"),
    }
}

#[derive(Serialize)]
struct SourceView {
    name: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    url: &'static str,
    metrics: &'static [&'static str],
}

#[derive(Serialize)]
struct ProfileView {
    code: &'static str,
    name: &'static str,
    plain: String,
    median_price: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    price_month: String,
    median_rent: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    rent_month: String,
    rent_growth_1y: Option<GoFloat>,
    property_tax_rate: Option<GoFloat>,
    crime_per_1000: Option<GoFloat>,
    sources: Vec<SourceView>,
}

fn profile_view(profile: Profile) -> ProfileView {
    let mut sources = Vec::new();
    let (mut median_price, mut price_month) = (None, String::new());
    if profile.median_price > 0.0 {
        median_price = Some(profile.median_price.round() as i64);
        price_month = profile.price_month.map(month).unwrap_or_default();
        sources.push(SourceView {
            name: "Zillow Home Value Index".to_string(),
            url: ZILLOW_RESEARCH_URL,
            metrics: &["median_price"],
        });
    }
    let (mut median_rent, mut rent_month) = (None, String::new());
    if profile.median_rent > 0.0 {
        median_rent = Some(profile.median_rent.round() as i64);
        rent_month = profile.rent_month.map(month).unwrap_or_default();
        sources.push(SourceView {
            name: "Zillow Observed Rent Index".to_string(),
            url: ZILLOW_RESEARCH_URL,
            metrics: &["median_rent", "rent_growth_1y"],
        });
    }
    let text = profile.text;
    if !text.property_tax_source.is_empty() {
        sources.push(SourceView {
            name: text.property_tax_source,
            url: "",
            metrics: &["property_tax_rate"],
        });
    }
    if !text.crime_source.is_empty() {
        sources.push(SourceView {
            name: text.crime_source,
            url: "",
            metrics: &["crime_per_1000"],
        });
    }
    ProfileView {
        code: profile.market.code,
        name: profile.market.name,
        plain: text.plain,
        median_price,
        price_month,
        median_rent,
        rent_month,
        rent_growth_1y: profile.rent_growth_1y.map(GoFloat),
        property_tax_rate: text.property_tax_rate.map(GoFloat),
        crime_per_1000: text.crime_per_1000.map(GoFloat),
        sources,
    }
}

#[derive(Serialize)]
struct ProfilesView {
    markets: Vec<ProfileView>,
}

#[derive(Serialize)]
struct SingleProfileView {
    market: ProfileView,
}

async fn list_profiles(State(handler): State<Arc<ProfileHandler>>) -> Response {
    let markets = handler
        .profiles
        .profiles()
        .await
        .into_iter()
        .map(profile_view)
        .collect();
    cached(
        web::json(StatusCode::OK, &ProfilesView { markets }),
        CACHE_HOUR,
    )
}

async fn get_profile(
    State(handler): State<Arc<ProfileHandler>>,
    path: Result<Path<String>, PathRejection>,
) -> Response {
    let profile = match parse_code(&path_code(path)) {
        Ok(market) => handler.profiles.profile(market.code).await,
        Err(error) => Err(error),
    };
    match profile {
        Ok(profile) => {
            let view = SingleProfileView {
                market: profile_view(profile),
            };
            cached(web::json(StatusCode::OK, &view), CACHE_HOUR)
        }
        Err(MarketError::UnknownMarket) => unknown_market(),
        Err(_) => web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not load market"),
    }
}
