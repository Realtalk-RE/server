use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use chrono::{DateTime, SecondsFormat, Utc};
use rt_core::accounts::Viewer;
use rt_core::web::{self, null_as_default};
use serde::{Deserialize, Serialize, Serializer};

use crate::application::ports::UseCases;
use crate::application::service::Clock;
use crate::domain::bbox::{filter_by_box, parse_bounding_box};
use crate::domain::{Listing, ListingError, MAX_LIMIT, NewListing, PropertyDraft, parse_code};

const MAX_REQUEST_BYTES: usize = 32 << 10;
const MAX_PHOTO_BYTES: usize = 10 << 20;
const PUBLIC_CACHE: &str = "public, max-age=300";

pub struct HttpHandler {
    listings: Arc<dyn UseCases>,
    now: Clock,
}

impl HttpHandler {
    pub fn new(listings: Arc<dyn UseCases>) -> Self {
        Self {
            listings,
            now: Arc::new(Utc::now),
        }
    }

    pub fn with_clock(mut self, now: Clock) -> Self {
        self.now = now;
        self
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/listings", get(list))
        .route("/api/v1/listings/{id}", get(show))
        .with_state(handler)
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/listings/lookup", get(lookup))
        .route("/api/v1/listings/photos", post(upload_photo))
        .route("/api/v1/listings", post(create))
        .route("/api/v1/listings/{id}", delete(remove))
        .with_state(handler)
}

fn go_float<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    const EXACT_INTEGER_LIMIT: f64 = 9_007_199_254_740_992.0;
    if value.fract() == 0.0 && value.abs() < EXACT_INTEGER_LIMIT {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

#[derive(Serialize)]
struct PosterView {
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    handle: String,
    avatar_url: String,
    verified: bool,
    meta: String,
}

#[derive(Serialize)]
struct ListingView {
    id: String,
    source: &'static str,
    market: String,
    title: String,
    address: String,
    city: String,
    state: String,
    zip_code: String,
    #[serde(serialize_with = "go_float")]
    latitude: f64,
    #[serde(serialize_with = "go_float")]
    longitude: f64,
    price: i64,
    original_price: i64,
    bedrooms: i64,
    #[serde(serialize_with = "go_float")]
    bathrooms: f64,
    square_feet: i64,
    lot_square_feet: i64,
    property_type: String,
    units: i64,
    days_listed: i64,
    listed_at: String,
    rent_estimate: i64,
    listing_url: String,
    listing_site: String,
    image_url: String,
    photo_urls: Vec<String>,
    posted_by: PosterView,
}

#[derive(Serialize)]
struct PropertyDraftView {
    market: String,
    title: String,
    address: String,
    city: String,
    state: String,
    zip_code: String,
    #[serde(serialize_with = "go_float")]
    latitude: f64,
    #[serde(serialize_with = "go_float")]
    longitude: f64,
    price: i64,
    bedrooms: i64,
    #[serde(serialize_with = "go_float")]
    bathrooms: f64,
    square_feet: i64,
    property_type: String,
    units: i64,
    rent_estimate: i64,
    listing_url: String,
    listing_site: String,
    image_url: String,
}

#[derive(Serialize)]
struct SourceView {
    name: &'static str,
    url: &'static str,
    as_of: String,
}

#[derive(Serialize)]
struct CenterView {
    #[serde(serialize_with = "go_float")]
    latitude: f64,
    #[serde(serialize_with = "go_float")]
    longitude: f64,
}

#[derive(Serialize)]
struct SearchView {
    center: CenterView,
    listings: Vec<ListingView>,
    market: &'static str,
    name: &'static str,
    sources: Vec<SourceView>,
}

#[derive(Serialize)]
struct ListingBody {
    listing: ListingView,
}

#[derive(Serialize)]
struct PhotoBody {
    url: String,
}

#[derive(Serialize)]
struct PropertyBody {
    property: PropertyDraftView,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CreateListingRequest {
    #[serde(deserialize_with = "null_as_default")]
    market: String,
    #[serde(deserialize_with = "null_as_default")]
    title: String,
    #[serde(deserialize_with = "null_as_default")]
    address: String,
    #[serde(deserialize_with = "null_as_default")]
    city: String,
    #[serde(deserialize_with = "null_as_default")]
    state: String,
    #[serde(deserialize_with = "null_as_default")]
    zip_code: String,
    #[serde(deserialize_with = "null_as_default")]
    latitude: f64,
    #[serde(deserialize_with = "null_as_default")]
    longitude: f64,
    #[serde(deserialize_with = "null_as_default")]
    price: i64,
    #[serde(deserialize_with = "null_as_default")]
    original_price: i64,
    #[serde(deserialize_with = "null_as_default")]
    bedrooms: i64,
    #[serde(deserialize_with = "null_as_default")]
    bathrooms: f64,
    #[serde(deserialize_with = "null_as_default")]
    square_feet: i64,
    #[serde(deserialize_with = "null_as_default")]
    property_type: String,
    #[serde(deserialize_with = "null_as_default")]
    units: i64,
    #[serde(deserialize_with = "null_as_default")]
    rent_estimate: i64,
    #[serde(deserialize_with = "null_as_default")]
    listing_url: String,
    #[serde(deserialize_with = "null_as_default")]
    image_url: String,
    #[serde(deserialize_with = "null_as_default")]
    photo_urls: Vec<String>,
}

impl From<CreateListingRequest> for NewListing {
    fn from(request: CreateListingRequest) -> Self {
        NewListing {
            market: request.market,
            title: request.title,
            address: request.address,
            city: request.city,
            state: request.state,
            zip_code: request.zip_code,
            latitude: request.latitude,
            longitude: request.longitude,
            price: request.price,
            original_price: request.original_price,
            bedrooms: request.bedrooms,
            bathrooms: request.bathrooms,
            square_feet: request.square_feet,
            property_type: request.property_type,
            units: request.units,
            rent_estimate: request.rent_estimate,
            listing_url: request.listing_url,
            image_url: request.image_url,
            photo_urls: request.photo_urls,
        }
    }
}

impl From<PropertyDraft> for PropertyDraftView {
    fn from(draft: PropertyDraft) -> Self {
        PropertyDraftView {
            market: draft.market,
            title: draft.title,
            address: draft.address,
            city: draft.city,
            state: draft.state,
            zip_code: draft.zip_code,
            latitude: draft.latitude,
            longitude: draft.longitude,
            price: draft.price,
            bedrooms: draft.bedrooms,
            bathrooms: draft.bathrooms,
            square_feet: draft.square_feet,
            property_type: draft.property_type,
            units: draft.units,
            rent_estimate: draft.rent_estimate,
            listing_url: draft.listing_url,
            listing_site: draft.listing_site,
            image_url: draft.image_url,
        }
    }
}

fn format_seconds(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn listing_view(listing: Listing, now: DateTime<Utc>) -> ListingView {
    let photo_urls = if listing.photo_urls.is_empty() && !listing.image_url.is_empty() {
        vec![listing.image_url.clone()]
    } else {
        listing.photo_urls.clone()
    };
    ListingView {
        photo_urls,
        days_listed: listing.days_listed(now),
        listed_at: listing.listed_at.map(format_seconds).unwrap_or_default(),
        id: listing.id,
        source: listing.source.as_str(),
        market: listing.market,
        title: listing.title,
        address: listing.address,
        city: listing.city,
        state: listing.state,
        zip_code: listing.zip_code,
        latitude: listing.latitude,
        longitude: listing.longitude,
        price: listing.price,
        original_price: listing.original_price,
        bedrooms: listing.bedrooms,
        bathrooms: listing.bathrooms,
        square_feet: listing.square_feet,
        lot_square_feet: listing.lot_square_feet,
        property_type: listing.property_type,
        units: listing.units,
        rent_estimate: listing.rent_estimate,
        listing_url: listing.listing_url,
        listing_site: listing.listing_site,
        image_url: listing.image_url,
        posted_by: PosterView {
            name: listing.posted_by.name,
            handle: listing.posted_by.handle,
            avatar_url: listing.posted_by.avatar_url,
            verified: listing.posted_by.verified,
            meta: listing.posted_by.meta,
        },
    }
}

fn query_unescape(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => decoded.push(b' '),
            b'%' => {
                let high = char::from(*bytes.get(index + 1)?).to_digit(16)?;
                let low = char::from(*bytes.get(index + 2)?).to_digit(16)?;
                decoded.push((high * 16 + low) as u8);
                index += 2;
            }
            byte => decoded.push(byte),
        }
        index += 1;
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}

fn query_value(query: Option<&str>, name: &str) -> String {
    query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.contains(';'))
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((query_unescape(key)?, query_unescape(value)?))
        })
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
        .unwrap_or_default()
}

fn parse_limit(value: &str) -> i64 {
    value.parse().unwrap_or_else(|_| {
        let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
        let overflowed = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
        match (overflowed, value.starts_with('-')) {
            (true, false) => i64::MAX,
            (true, true) => i64::MIN,
            (false, _) => 0,
        }
    })
}

fn cached(mut response: Response, policy: &'static str) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    response
}

fn authentication_required() -> Response {
    web::error(StatusCode::UNAUTHORIZED, "authentication required")
}

fn listing_error(action: &str, error: ListingError) -> Response {
    let status = match &error {
        ListingError::Invalid(_) => StatusCode::BAD_REQUEST,
        ListingError::NotFound => return web::error(StatusCode::NOT_FOUND, "not found"),
        ListingError::ProfileMissing => StatusCode::CONFLICT,
        ListingError::LookupUnavailable | ListingError::PhotosUnavailable => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        ListingError::UnknownMarket | ListingError::Other(_) => {
            tracing::error!(action, %error, "Listing request failed");
            return web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong");
        }
    };
    web::error(status, &error.to_string())
}

async fn lookup(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    RawQuery(query): RawQuery,
) -> Response {
    if viewer.user_id().is_none() {
        return authentication_required();
    }
    match handler
        .listings
        .lookup(&query_value(query.as_deref(), "q"))
        .await
    {
        Ok(draft) => cached(
            web::json(
                StatusCode::OK,
                &PropertyBody {
                    property: draft.into(),
                },
            ),
            "no-store",
        ),
        Err(error) => listing_error("look up property", error),
    }
}

async fn upload_photo(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    body: Body,
) -> Response {
    if viewer.user_id().is_none() {
        return authentication_required();
    }
    let bytes = match web::read_body(body, MAX_PHOTO_BYTES).await {
        Ok(bytes) => bytes,
        Err(web::BodyError::TooLarge) => {
            return web::error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "the photo is larger than 10 MB",
            );
        }
        Err(_) => return web::error(StatusCode::BAD_REQUEST, "invalid photo upload"),
    };
    match handler.listings.upload_photo(bytes.to_vec()).await {
        Ok(url) => web::json(StatusCode::CREATED, &PhotoBody { url }),
        Err(error) => listing_error("upload listing photo", error),
    }
}

async fn list(State(handler): State<Arc<HttpHandler>>, RawQuery(query): RawQuery) -> Response {
    let query = query.as_deref();
    let mut code = query_value(query, "market");
    if code.is_empty() {
        code = "PHX".to_string();
    }
    let Ok(market) = parse_code(&code) else {
        return web::error(StatusCode::NOT_FOUND, "unknown market");
    };
    let mut limit = parse_limit(&query_value(query, "limit"));
    let area = match parse_bounding_box(&query_value(query, "bbox")) {
        Ok(area) => area,
        Err(error) => return web::error(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    if area.is_some() {
        limit = MAX_LIMIT;
    }

    let result = match handler.listings.search(market, limit).await {
        Ok(result) => result,
        Err(error) => {
            tracing::error!(market = market.code, %error, "Search listings");
            return web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not load listings");
        }
    };
    let mut listings = result.listings;
    if let Some(area) = area {
        listings = filter_by_box(listings, area);
    }
    let now = (handler.now)();
    let mut sources = vec![SourceView {
        name: "RealTalk members",
        url: "",
        as_of: format_seconds(now),
    }];
    if let Some(as_of) = result.third_party_as_of {
        sources.push(SourceView {
            name: "RentCast",
            url: "https://www.rentcast.io",
            as_of: format_seconds(as_of),
        });
    }
    let view = SearchView {
        center: CenterView {
            latitude: market.latitude,
            longitude: market.longitude,
        },
        listings: listings
            .into_iter()
            .map(|listing| listing_view(listing, now))
            .collect(),
        market: market.code,
        name: market.name,
        sources,
    };
    cached(web::json(StatusCode::OK, &view), PUBLIC_CACHE)
}

async fn show(State(handler): State<Arc<HttpHandler>>, Path(id): Path<String>) -> Response {
    match handler.listings.get(&id).await {
        Ok(listing) => cached(
            web::json(
                StatusCode::OK,
                &ListingBody {
                    listing: listing_view(listing, (handler.now)()),
                },
            ),
            PUBLIC_CACHE,
        ),
        Err(error) => listing_error("get listing", error),
    }
}

async fn decode_request(body: Body) -> Result<CreateListingRequest, &'static str> {
    const INVALID: &str = "invalid JSON request";
    let bytes = web::read_body(body, MAX_REQUEST_BYTES)
        .await
        .map_err(|_| INVALID)?;
    let mut values = serde_json::Deserializer::from_slice(&bytes).into_iter();
    let value: serde_json::Value = values.next().and_then(Result::ok).ok_or(INVALID)?;
    let request = match value {
        serde_json::Value::Null => CreateListingRequest::default(),
        serde_json::Value::Object(_) => serde_json::from_value(value).map_err(|_| INVALID)?,
        _ => return Err(INVALID),
    };
    if !bytes[values.byte_offset()..]
        .iter()
        .all(|byte| b" \t\r\n".contains(byte))
    {
        return Err("request body must contain one JSON object");
    }
    Ok(request)
}

async fn create(State(handler): State<Arc<HttpHandler>>, viewer: Viewer, body: Body) -> Response {
    let Some(actor) = viewer.user_id() else {
        return authentication_required();
    };
    let request = match decode_request(body).await {
        Ok(request) => request,
        Err(message) => return web::error(StatusCode::BAD_REQUEST, message),
    };
    match handler.listings.create(actor, request.into()).await {
        Ok(listing) => web::json(
            StatusCode::CREATED,
            &ListingBody {
                listing: listing_view(listing, (handler.now)()),
            },
        ),
        Err(error) => listing_error("create listing", error),
    }
}

async fn remove(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Response {
    let Some(actor) = viewer.user_id() else {
        return authentication_required();
    };
    match handler.listings.delete(actor, &id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => listing_error("delete listing", error),
    }
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use axum::http::{HeaderMap, Method, Request};
    use rt_core::accounts::Identity;
    use serde_json::{Value, json};
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::*;
    use crate::application::service::Service;
    use crate::domain::Source;
    use crate::testing::*;

    fn app(service: Service) -> Router {
        let handler = Arc::new(
            HttpHandler::new(Arc::new(service))
                .with_clock(FakeClock::new("2026-11-15T00:00:00Z").clock()),
        );
        public_routes(handler.clone()).merge(routes(handler))
    }

    fn empty_app() -> Router {
        app(Service::new(None, FakeStore::with(Vec::new())))
    }

    async fn call(
        app: &Router,
        method: Method,
        target: &str,
        signed_in: bool,
        body: &str,
    ) -> (StatusCode, HeaderMap, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(target)
            .body(Body::from(body.to_string()))
            .unwrap();
        if signed_in {
            request.extensions_mut().insert(Identity {
                user_id: Uuid::new_v4(),
                clerk_user_id: "clerk".into(),
            });
        }
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, headers, value)
    }

    const LOOKUP: &str = "/api/v1/listings/lookup?q=1234+E+Main+St%2C+Mesa%2C+AZ+85201";

    #[tokio::test]
    async fn lookup_endpoint() {
        let app = app(Service::new(
            Some(mesa_sale(MESA_ADDRESS)),
            FakeStore::with(Vec::new()),
        ));
        let (status, _, body) = call(&app, Method::GET, LOOKUP, false, "").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, json!({"error": "authentication required"}));

        let (status, headers, body) = call(&app, Method::GET, LOOKUP, true, "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(body["property"]["market"], "PHX");
        assert_eq!(body["property"]["price"], 412_500);
        assert_eq!(body["property"]["bathrooms"].to_string(), "2");

        let empty = "/api/v1/listings/lookup?q=";
        let (status, _, _) = call(&app, Method::GET, empty, true, "").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn lookup_endpoint_without_rentcast() {
        let target = "/api/v1/listings/lookup?q=12+Main+St";
        let (status, _, body) = call(&empty_app(), Method::GET, target, true, "").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            body,
            json!({"error": "address lookup is not available right now"})
        );
    }

    #[tokio::test]
    async fn photo_upload_endpoint() {
        let stored = FakeImages::new(Some("https://cdn.test/listing-photos/a.jpg"));
        let app =
            app(Service::new(None, FakeStore::with(Vec::new())).with_photo_mirror(stored.clone()));
        let target = "/api/v1/listings/photos";

        let (status, _, _) = call(&app, Method::POST, target, false, "jpeg").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let (status, _, body) = call(&app, Method::POST, target, true, "jpeg").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(
            body,
            json!({"url": "https://cdn.test/listing-photos/a.jpg"})
        );

        let (status, _, body) = call(&app, Method::POST, target, true, "").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, json!({"error": "the photo could not be decoded"}));

        let oversized = "x".repeat(MAX_PHOTO_BYTES + 1);
        let (status, _, body) = call(&app, Method::POST, target, true, &oversized).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(body, json!({"error": "the photo is larger than 10 MB"}));

        let (status, _, body) = call(&empty_app(), Method::POST, target, true, "jpeg").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            body,
            json!({"error": "photo uploads are not available right now"})
        );
    }

    #[tokio::test]
    async fn list_endpoint() {
        let sale = FakeSale::with(SaleState {
            listings: vec![Listing {
                id: "rc-1".into(),
                source: Source::RentCast,
                market: "PHX".into(),
                title: "12 Main St".into(),
                price: 412_500,
                listed_at: Some(time("2026-11-01T00:00:00Z")),
                listing_url: "https://www.zillow.com/homes/x_rb/".into(),
                listing_site: "Zillow".into(),
                ..Listing::default()
            }],
            ..SaleState::default()
        });
        let app = app(Service::new(Some(sale), FakeStore::with(Vec::new()))
            .with_clock(FakeClock::new("2026-11-15T00:00:00Z").clock()));
        let (status, headers, body) =
            call(&app, Method::GET, "/api/v1/listings?market=phx", false, "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(headers[header::CACHE_CONTROL], PUBLIC_CACHE);
        assert_eq!(body["market"], "PHX");
        assert_eq!(body["listings"].as_array().unwrap().len(), 1);
        assert_eq!(body["sources"].as_array().unwrap().len(), 2);
        assert_eq!(body["sources"][0]["as_of"], "2026-11-15T00:00:00Z");
        let got = &body["listings"][0];
        assert_eq!(got["days_listed"], 14);
        assert_eq!(got["listed_at"], "2026-11-01T00:00:00Z");
        assert_eq!(got["listing_site"], "Zillow");
        assert_eq!(got["source"], "rentcast");
        assert!(got["posted_by"].get("handle").is_none());

        for (target, expected, message) in [
            (
                "/api/v1/listings?market=NYC",
                StatusCode::NOT_FOUND,
                "unknown market",
            ),
            (
                "/api/v1/listings?bbox=1,2,3",
                StatusCode::BAD_REQUEST,
                "bbox must be west,south,east,north",
            ),
        ] {
            let (status, _, body) = call(&app, Method::GET, target, false, "").await;
            assert_eq!(status, expected);
            assert_eq!(body, json!({ "error": message }));
        }

        let outside = "/api/v1/listings?bbox=-112,33,-111,34";
        let (_, _, body) = call(&app, Method::GET, outside, false, "").await;
        assert_eq!(body["listings"], json!([]));
    }

    #[tokio::test]
    async fn get_endpoint_not_found() {
        let target = format!("/api/v1/listings/{}", Uuid::new_v4());
        let (status, _, body) = call(&empty_app(), Method::GET, &target, false, "").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, json!({"error": "not found"}));
    }

    #[tokio::test]
    async fn create_and_delete_endpoints() {
        let store = FakeStore::with(Vec::new());
        let app = app(Service::new(None, store.clone()));
        let body = json!({
            "market": "PHX", "title": "3/2 ranch", "address": "12 Main St", "city": "Mesa",
            "state": "AZ", "zip_code": null, "latitude": 33.41, "longitude": -111.83,
            "price": 412_500, "property_type": "Single Family",
            "listing_url": "https://www.zillow.com/homedetails/1",
            "photo_urls": ["https://photos.zillowstatic.com/a.jpg", "https://photos.zillowstatic.com/b.jpg"],
        })
        .to_string();
        let target = "/api/v1/listings";

        let (status, _, _) = call(&app, Method::POST, target, false, &body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let (status, headers, created) = call(&app, Method::POST, target, true, &body).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert!(headers.get(header::CACHE_CONTROL).is_none());
        assert_eq!(store.0.lock().unwrap().created.len(), 1);
        assert_eq!(
            store.0.lock().unwrap().created[0].listing.image_url,
            "https://photos.zillowstatic.com/a.jpg"
        );

        let trailing = format!("{body} {{}}");
        let too_large = format!("{{\"title\":\"{}\"}}", "a".repeat(MAX_REQUEST_BYTES));
        for (bad, message) in [
            (
                r#"{"market":"PHX","price":-1}"#,
                "title must be 1-120 characters",
            ),
            (r#"{"nope":1}"#, "invalid JSON request"),
            ("[]", "invalid JSON request"),
            ("null", "market must be one of the markets the map covers"),
            (&too_large, "invalid JSON request"),
            (&trailing, "request body must contain one JSON object"),
        ] {
            let (status, _, answer) = call(&app, Method::POST, target, true, bad).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(answer, json!({ "error": message }), "{bad:.40}");
        }

        let target = format!("/api/v1/listings/{}", Uuid::new_v4());
        let (status, _, _) = call(&app, Method::DELETE, &target, false, "").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _, _) = call(&app, Method::DELETE, &target, true, "").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    #[test]
    fn limits_parse_like_atoi() {
        assert_eq!(parse_limit("12"), 12);
        assert_eq!(parse_limit("x"), 0);
        assert_eq!(parse_limit("99999999999999999999"), i64::MAX);
        assert_eq!(parse_limit("-99999999999999999999"), i64::MIN);
    }
}
