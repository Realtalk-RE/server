use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use rt_core::accounts::Identity;
use rt_market::{Market, Point};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use crate::application::{PortfolioStore, Service, ValueSeries};
use crate::domain::*;

type Rows = HashMap<Uuid, Vec<Property>>;

#[derive(Default)]
struct MemoryStore(Mutex<Rows>, Mutex<Option<TownVisibility>>);

#[async_trait]
impl PortfolioStore for MemoryStore {
    async fn list(&self, owner: Uuid) -> anyhow::Result<Vec<Property>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(&owner)
            .cloned()
            .unwrap_or_default())
    }

    async fn create(&self, owner: Uuid, property: &Property) -> anyhow::Result<()> {
        let mut rows = self.0.lock().unwrap();
        rows.entry(owner).or_default().push(property.clone());
        Ok(())
    }

    async fn update(&self, owner: Uuid, property: &Property) -> anyhow::Result<bool> {
        let mut rows = self.0.lock().unwrap();
        let row = rows
            .entry(owner)
            .or_default()
            .iter_mut()
            .find(|row| row.id == property.id);
        Ok(row.map(|row| *row = property.clone()).is_some())
    }

    async fn delete(&self, owner: Uuid, id: Uuid) -> anyhow::Result<bool> {
        let mut rows = self.0.lock().unwrap();
        let owned = rows.entry(owner).or_default();
        let before = owned.len();
        owned.retain(|row| row.id != id);
        Ok(owned.len() < before)
    }

    async fn set_public(&self, owner: Uuid, id: Uuid, public: bool) -> anyhow::Result<bool> {
        let mut rows = self.0.lock().unwrap();
        let row = rows
            .entry(owner)
            .or_default()
            .iter_mut()
            .find(|row| row.id == id);
        Ok(row.map(|row| row.is_public = public).is_some())
    }

    async fn set_location(
        &self,
        owner: Uuid,
        id: Uuid,
        location: Option<Location>,
    ) -> anyhow::Result<bool> {
        let mut rows = self.0.lock().unwrap();
        let row = rows
            .entry(owner)
            .or_default()
            .iter_mut()
            .find(|row| row.id == id);
        Ok(row
            .map(|row| {
                row.latitude = location.map(|spot| spot.latitude);
                row.longitude = location.map(|spot| spot.longitude);
            })
            .is_some())
    }

    async fn town_visibility(&self, _owner: Uuid) -> anyhow::Result<Option<TownVisibility>> {
        Ok(*self.1.lock().unwrap())
    }

    async fn set_town_visibility(
        &self,
        _owner: Uuid,
        visibility: Option<TownVisibility>,
    ) -> anyhow::Result<()> {
        *self.1.lock().unwrap() = visibility;
        Ok(())
    }

    async fn public_town(&self, handle: &str, limit: i64) -> anyhow::Result<Option<PublicTown>> {
        let Some(visibility) = *self.1.lock().unwrap() else {
            return Ok(None);
        };
        let rows = self.0.lock().unwrap();
        Ok(Some(PublicTown {
            handle: handle.to_string(),
            visibility,
            homes: rows
                .values()
                .flatten()
                .take(usize::try_from(limit)?)
                .map(|property| TownHome {
                    id: property.id,
                    name: property.input.name.clone(),
                    market: property.input.market.clone(),
                    property_type: property.input.property_type.clone(),
                    units: property.input.units,
                    location: property.location(),
                })
                .collect(),
        }))
    }

    async fn public_by_id(&self, id: Uuid) -> anyhow::Result<Option<PublicDoor>> {
        let rows = self.0.lock().unwrap();
        Ok(rows
            .values()
            .flatten()
            .find(|row| row.id == id && row.is_public)
            .map(|property| PublicDoor {
                handle: "member".to_string(),
                property: Property {
                    input: Input {
                        address: String::new(),
                        ..property.input.clone()
                    },
                    ..property.clone()
                },
            }))
    }

    async fn public_by_handle(&self, handle: &str, limit: i64) -> anyhow::Result<Vec<PublicDoor>> {
        let rows = self.0.lock().unwrap();
        Ok(rows
            .values()
            .flatten()
            .filter(|row| row.is_public && handle == "member")
            .take(usize::try_from(limit)?)
            .map(|property| PublicDoor {
                handle: handle.to_string(),
                property: property.clone(),
            })
            .collect())
    }
}

struct Values(Vec<Point>);

#[async_trait]
impl ValueSeries for Values {
    async fn series(&self, market: Market) -> Vec<Point> {
        if market.code == "PHX" {
            self.0.clone()
        } else {
            Vec::new()
        }
    }
}

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

fn instant(year: i32, month: u32, day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).unwrap()
}

fn rising() -> Vec<Point> {
    [
        (2025, 1, 400000.0),
        (2025, 7, 420000.0),
        (2026, 1, 440000.0),
    ]
    .map(|(year, month, value)| Point {
        month: instant(year, month, 1),
        value,
    })
    .to_vec()
}

fn duplex() -> Input {
    Input {
        name: " Tempe duplex ".into(),
        city: "Tempe".into(),
        market: "phx".into(),
        property_type: "duplex".into(),
        units: 2,
        purchase_price: 410000,
        current_value: 455000,
        loan_balance: 300000,
        monthly_rent: 3600,
        monthly_mortgage: 2100,
        monthly_expenses: 860,
        ..Input::default()
    }
}

fn service_at(store: Arc<MemoryStore>, now: DateTime<Utc>) -> Service {
    Service::new(store).with_clock(Arc::new(move || now))
}

fn memory_service() -> Service {
    Service::new(Arc::new(MemoryStore::default()))
}

#[test]
fn normalized_trims_uppercases_and_defaults_units() {
    let clean = Input {
        units: 0,
        ..duplex()
    }
    .normalized()
    .unwrap();
    assert_eq!(clean.name, "Tempe duplex");
    assert_eq!(clean.market, "PHX");
    assert_eq!(clean.units, 1);
}

#[test]
fn normalized_rejects_bad_fields_with_go_messages() {
    type Change = fn(&mut Input);
    let cases: [(Change, &str); 9] = [
        (
            |input| input.name = "  ".into(),
            "name must be 1 to 80 characters",
        ),
        (
            |input| input.city = String::new(),
            "city must be 1 to 80 characters",
        ),
        (
            |input| input.market = "NYC".into(),
            "market must be one of PHX, AUS, DFW, IND, LAS, or empty",
        ),
        (
            |input| input.property_type = "castle".into(),
            "type must be one of single-family, multifamily, duplex, short-term, fixer, land, commercial",
        ),
        (
            |input| input.monthly_rent = -1,
            "monthly rent must be 0 to 10000000",
        ),
        (
            |input| input.units = MAX_UNITS + 1,
            "units must be 1 to 1000",
        ),
        (
            |input| input.loan_balance = MAX_DOLLARS + 1,
            "loan balance must be 0 to 1000000000",
        ),
        (
            |input| input.name = "é".repeat(MAX_NAME_CHARS + 1),
            "name must be 1 to 80 characters",
        ),
        (
            |input| input.address = "a".repeat(MAX_ADDRESS_CHARS + 1),
            "address must be at most 200 characters",
        ),
    ];
    for (change, message) in cases {
        let mut input = duplex();
        change(&mut input);
        let error = input.normalized().unwrap_err();
        assert_eq!(error.to_string(), format!("invalid property: {message}"));
    }
}

#[test]
fn summarize_adds_doors_cash_flow_and_equity() {
    let owned = |input| Property {
        input,
        ..Property::default()
    };
    let land = Input {
        name: "Lot".into(),
        city: "Buckeye".into(),
        property_type: "land".into(),
        units: 1,
        purchase_price: 90000,
        ..Input::default()
    };
    let summary = summarize(&[owned(duplex().normalized().unwrap()), owned(land)]);
    let expected = Summary {
        properties: 2,
        doors: 3,
        markets: 1,
        monthly_rent: 3600,
        monthly_cash_flow: 640,
        value: 545000,
        equity: 245000,
    };
    assert_eq!(summary, expected);
}

#[tokio::test]
async fn owners_are_kept_apart() {
    let service = memory_service();
    let (alice, bob) = (Uuid::new_v4(), Uuid::new_v4());
    let added = service.add(alice, duplex()).await.unwrap();
    assert!(matches!(
        service.remove(bob, added.id).await,
        Err(PortfolioError::NotFound)
    ));
    assert!(matches!(
        service.edit(bob, added.id, duplex()).await,
        Err(PortfolioError::NotFound)
    ));
    assert!(service.list(bob).await.unwrap().0.is_empty());
}

#[test]
fn estimates_move_with_the_market() {
    let estimated = |from, to| estimate(&rising(), 300000, from, to);
    assert_eq!(
        estimated(instant(2025, 1, 1), instant(2026, 1, 1)),
        Some(330000)
    );
    assert_eq!(
        estimated(instant(2025, 1, 1), instant(2027, 6, 1)),
        Some(330000)
    );
    assert_eq!(
        estimated(instant(2020, 1, 1), instant(2025, 7, 1)),
        Some(315000)
    );
    assert_eq!(
        estimate(&[], 300000, instant(2025, 1, 1), instant(2026, 1, 1)),
        None
    );
    assert_eq!(
        estimate(&rising(), 0, instant(2025, 1, 1), instant(2026, 1, 1)),
        None
    );
}

#[test]
fn history_runs_monthly_and_ends_today() {
    let points = history(
        &rising(),
        300000,
        instant(2025, 1, 1),
        instant(2025, 6, 1),
        instant(2025, 9, 15),
    );
    assert_eq!(points.len(), 4);
    assert_eq!((points[0].value, points[1].value), (300000, 315000));
    assert_eq!(points[3].date, day(2025, 9, 15));
}

#[tokio::test]
async fn list_fills_estimates_for_a_market_with_data() {
    let store = Arc::new(MemoryStore::default());
    let service =
        service_at(store.clone(), instant(2026, 3, 10)).with_values(Arc::new(Values(rising())));
    let owner = Uuid::new_v4();
    let input = Input {
        current_value: 300000,
        purchased_on: Some(day(2025, 7, 1)),
        ..duplex()
    };
    service.add(owner, input).await.unwrap();
    store.0.lock().unwrap().get_mut(&owner).unwrap()[0].value_as_of = Some(day(2025, 1, 1));

    let (properties, summary) = service.list(owner).await.unwrap();
    assert_eq!(properties[0].value(), 330000);
    assert_eq!(properties[0].value_source, "zillow-zhvi");
    assert_eq!(properties[0].history.len(), 9);
    assert_eq!(summary.value, 330000);
}

#[tokio::test]
async fn list_keeps_the_member_value_without_market_data() {
    for (market, points) in [("PHX", Vec::new()), ("", rising())] {
        let service = memory_service().with_values(Arc::new(Values(points)));
        let owner = Uuid::new_v4();
        let input = Input {
            market: market.into(),
            current_value: 300000,
            ..duplex()
        };
        service.add(owner, input).await.unwrap();
        let (properties, _) = service.list(owner).await.unwrap();
        assert_eq!(properties[0].value(), 300000);
        assert_eq!(properties[0].value_source, "member");
        assert!(properties[0].history.is_empty());
    }
}

#[tokio::test]
async fn edit_resets_value_as_of_only_when_the_value_changes() {
    let store = Arc::new(MemoryStore::default());
    let owner = Uuid::new_v4();
    let mut input = Input {
        current_value: 300000,
        ..duplex()
    };
    let first = service_at(store.clone(), instant(2026, 1, 5));
    let property = first.add(owner, input.clone()).await.unwrap();
    let later = service_at(store, instant(2026, 4, 9));
    let same = later.edit(owner, property.id, input.clone()).await.unwrap();
    assert_eq!(same.value_as_of, Some(day(2026, 1, 5)));
    input.current_value = 310000;
    input.monthly_rent = 3800;
    let changed = later.edit(owner, property.id, input).await.unwrap();
    assert_eq!(changed.value_as_of, Some(day(2026, 4, 9)));
    assert_eq!(changed.monthly_cash_flow(), 840);
}

fn app(service: Service) -> Router {
    let handler = Arc::new(HttpHandler::new(Arc::new(service)));
    routes(handler.clone()).merge(public_routes(handler))
}

async fn send(
    app: &Router,
    owner: Option<Uuid>,
    method: Method,
    path: &str,
    content_type: &str,
    body: &str,
) -> (StatusCode, String) {
    let mut request = Request::builder().method(method).uri(path);
    if !content_type.is_empty() {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    let mut request = request.body(Body::from(body.to_string())).unwrap();
    if let Some(user_id) = owner {
        request.extensions_mut().insert(Identity {
            user_id,
            clerk_user_id: "clerk".into(),
        });
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

async fn post(app: &Router, content_type: &str, body: &str) -> (StatusCode, String) {
    let owner = Some(Uuid::new_v4());
    send(
        app,
        owner,
        Method::POST,
        "/api/v1/portfolio",
        content_type,
        body,
    )
    .await
}

#[tokio::test]
async fn http_requires_sign_in() {
    let app = app(memory_service());
    let (status, body) = send(&app, None, Method::GET, "/api/v1/portfolio", "", "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, "{\"error\":\"authentication required\"}\n");
}

#[tokio::test]
async fn http_add_then_list_returns_totals() {
    let id = Uuid::from_u128(7);
    let service = service_at(Arc::default(), instant(2026, 11, 16)).with_ids(Arc::new(move || id));
    let app = app(service);
    let owner = Some(Uuid::new_v4());
    let (status, body) = send(
        &app,
        owner,
        Method::POST,
        "/api/v1/portfolio",
        "application/json",
        r#"{"name":"Mesa ranch","city":"Mesa","market":"PHX","type":"single-family","monthly_rent":2100,"monthly_mortgage":1500,"monthly_expenses":300,"purchase_price":380000,"loan_balance":290000}"#,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        body,
        "{\"property\":{\"id\":\"00000000-0000-0000-0000-000000000007\",\"name\":\"Mesa ranch\",\"address\":\"\",\"city\":\"Mesa\",\"market\":\"PHX\",\"type\":\"single-family\",\"units\":1,\"purchase_price\":380000,\"current_value\":0,\"loan_balance\":290000,\"monthly_rent\":2100,\"monthly_mortgage\":1500,\"monthly_expenses\":300,\"purchased_on\":\"\",\"monthly_cash_flow\":300,\"value\":380000,\"equity\":90000,\"updated_at\":\"2026-11-16T00:00:00Z\",\"value_as_of\":\"\",\"value_source\":\"\",\"is_public\":false,\"latitude\":null,\"longitude\":null,\"history\":[]}}\n"
    );
    let (status, body) = send(&app, owner, Method::GET, "/api/v1/portfolio", "", "").await;
    assert_eq!(status, StatusCode::OK);
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["properties"].as_array().unwrap().len(), 1);
    assert_eq!(body["summary"]["doors"], json!(1));
    assert_eq!(body["summary"]["monthly_cash_flow"], json!(300));

    let path = format!("/api/v1/portfolio/{id}");
    let (status, body) = send(&app, owner, Method::DELETE, &path, "", "").await;
    assert_eq!((status, body.as_str()), (StatusCode::NO_CONTENT, ""));
}

#[tokio::test]
async fn http_missing_or_malformed_ids_are_not_found() {
    let app = app(memory_service());
    let owner = Some(Uuid::new_v4());
    for path in [
        format!("/api/v1/portfolio/{}", Uuid::new_v4()),
        "/api/v1/portfolio/nope".to_string(),
    ] {
        let (status, body) = send(&app, owner, Method::DELETE, &path, "", "").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, "{\"error\":\"not found\"}\n");
    }
}

#[tokio::test]
async fn http_rejects_bad_bodies() {
    let app = app(memory_service());
    let oversized = format!("{{\"name\":\"{}\"}}", "a".repeat(8 << 10));
    let json_type = "application/json";
    let bad = StatusCode::BAD_REQUEST;
    for (content_type, body, status, message) in [
        (
            json_type,
            r#"{"name":"x","#,
            bad,
            "request body is not valid JSON",
        ),
        (json_type, "", bad, "request body is empty"),
        (
            json_type,
            r#"{"units":"many"}"#,
            bad,
            "units must be a whole number",
        ),
        (
            json_type,
            r#"{"owner_id":"z"}"#,
            bad,
            "unknown field owner_id",
        ),
        (
            json_type,
            r#"{"name":"x"}{"name":"z"}"#,
            bad,
            "request body must contain one JSON object",
        ),
        (
            json_type,
            r#"["name"]"#,
            bad,
            "request body must be a JSON object",
        ),
        (
            json_type,
            r#"{"monthly_rent":1.5}"#,
            bad,
            "monthly_rent must be a whole number",
        ),
        (
            json_type,
            r#"{"purchase_price":99999999999999999999}"#,
            bad,
            "purchase_price must be a whole number",
        ),
        (
            json_type,
            r#"{"name":"x","city":"y","type":"land","units":-1}"#,
            bad,
            "invalid property: units must be 1 to 1000",
        ),
        (
            json_type,
            r#"{"purchased_on":"March"}"#,
            bad,
            "invalid property: purchased_on must be a date like 2024-03-12",
        ),
        (
            json_type,
            oversized.as_str(),
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body is too large",
        ),
        (
            "text/plain",
            "{}",
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content type must be application/json",
        ),
    ] {
        let (got, response) = post(&app, content_type, body).await;
        assert_eq!(got, status, "{body}");
        let response: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(response["error"], message, "{body}");
    }
    let accepted = r#"{"name":"x","city":"y","type":"land"}"#;
    let (status, _) = post(&app, "application/json; charset=utf-8", accepted).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn http_shared_door_shows_numbers_only_and_private_door_is_hidden() {
    let id = Uuid::from_u128(9);
    let service = service_at(Arc::default(), instant(2026, 11, 16)).with_ids(Arc::new(move || id));
    let app = app(service);
    let owner = Some(Uuid::new_v4());
    let (status, _) = send(
        &app,
        owner,
        Method::POST,
        "/api/v1/portfolio",
        "application/json",
        r#"{"name":"Mesa ranch","address":"1 Main St","city":"Mesa","market":"PHX","type":"single-family","monthly_rent":2100,"monthly_mortgage":1500,"monthly_expenses":300,"purchase_price":380000,"loan_balance":290000,"purchased_on":"2024-03-12"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let door = format!("/api/v1/doors/{id}");
    let (status, body) = send(&app, None, Method::GET, &door, "", "").await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::NOT_FOUND, "{\"error\":\"not found\"}\n")
    );

    let share = format!("/api/v1/portfolio/{id}/public");
    let (status, _) = send(
        &app,
        owner,
        Method::PUT,
        &share,
        "application/json",
        r#"{"public":true}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, body) = send(&app, None, Method::GET, &door, "", "").await;
    assert_eq!(status, StatusCode::OK);
    let view: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(view["name"], json!("Mesa ranch"));
    assert_eq!(view["purchased_year"], json!(2024));
    for hidden in [
        "address",
        "loan_balance",
        "monthly_mortgage",
        "monthly_expenses",
    ] {
        assert!(view.get(hidden).is_none(), "{hidden} leaked");
    }

    let (status, body) = send(
        &app,
        None,
        Method::GET,
        "/api/v1/profiles/member/doors",
        "",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(list["doors"].as_array().unwrap().len(), 1);

    let (status, _) = send(
        &app,
        owner,
        Method::PUT,
        &share,
        "application/json",
        r#"{"public":false}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(&app, None, Method::GET, &door, "", "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn http_only_the_owner_can_share_a_door() {
    let id = Uuid::from_u128(11);
    let service = service_at(Arc::default(), instant(2026, 11, 16)).with_ids(Arc::new(move || id));
    let app = app(service);
    let owner = Some(Uuid::new_v4());
    send(
        &app,
        owner,
        Method::POST,
        "/api/v1/portfolio",
        "application/json",
        r#"{"name":"Mesa ranch","city":"Mesa","type":"single-family"}"#,
    )
    .await;
    let share = format!("/api/v1/portfolio/{id}/public");
    let (status, _) = send(
        &app,
        Some(Uuid::new_v4()),
        Method::PUT,
        &share,
        "application/json",
        r#"{"public":true}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &app,
        None,
        Method::PUT,
        &share,
        "application/json",
        r#"{"public":true}"#,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(
        &app,
        owner,
        Method::PUT,
        &share,
        "application/json",
        r#"{"public":"yes"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn town_is_private_until_shared_and_area_hides_names_and_blurs_spots() {
    let owner = Uuid::new_v4();
    let app = app(memory_service());
    let (status, _) = send(&app, None, Method::GET, "/api/v1/profiles/ann/town", "", "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, created) = send(
        &app,
        Some(owner),
        Method::POST,
        "/api/v1/portfolio",
        "application/json",
        r#"{"name":"Tempe duplex","city":"Tempe","market":"PHX","type":"duplex","units":2}"#,
    )
    .await;
    let id = serde_json::from_str::<Value>(&created).unwrap()["property"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, _) = send(
        &app,
        Some(owner),
        Method::PUT,
        &format!("/api/v1/portfolio/{id}/location"),
        "application/json",
        r#"{"latitude":33.42551,"longitude":-111.94003}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = send(
        &app,
        Some(owner),
        Method::PUT,
        "/api/v1/portfolio/town",
        "application/json",
        r#"{"visibility":"area"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, mine) = send(
        &app,
        Some(owner),
        Method::GET,
        "/api/v1/portfolio/town",
        "",
        "",
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(&mine).unwrap(),
        json!({"visibility": "area"})
    );

    let (status, body) = send(&app, None, Method::GET, "/api/v1/profiles/ann/town", "", "").await;
    assert_eq!(status, StatusCode::OK);
    let town: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(town["visibility"], "area");
    assert_eq!(town["homes"][0]["name"], "");
    assert_eq!(town["homes"][0]["latitude"], 33.43);
    assert_eq!(town["homes"][0]["longitude"], -111.94);
    assert!(town["homes"][0].get("monthly_rent").is_none());

    send(
        &app,
        Some(owner),
        Method::PUT,
        "/api/v1/portfolio/town",
        "application/json",
        r#"{"visibility":"exact"}"#,
    )
    .await;
    let (_, body) = send(&app, None, Method::GET, "/api/v1/profiles/ann/town", "", "").await;
    let town: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(town["homes"][0]["name"], "Tempe duplex");
    assert_eq!(town["homes"][0]["latitude"], 33.42551);

    send(
        &app,
        Some(owner),
        Method::PUT,
        "/api/v1/portfolio/town",
        "application/json",
        r#"{"visibility":null}"#,
    )
    .await;
    let (status, _) = send(&app, None, Method::GET, "/api/v1/profiles/ann/town", "", "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn location_and_visibility_reject_bad_input() {
    let owner = Uuid::new_v4();
    let app = app(memory_service());
    let id = Uuid::new_v4();
    for body in [
        r#"{"latitude":91,"longitude":0}"#,
        r#"{"latitude":10}"#,
        r#"{"latitude":10,"longitude":0,"extra":1}"#,
    ] {
        let (status, _) = send(
            &app,
            Some(owner),
            Method::PUT,
            &format!("/api/v1/portfolio/{id}/location"),
            "application/json",
            body,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (status, _) = send(
        &app,
        Some(owner),
        Method::PUT,
        "/api/v1/portfolio/town",
        "application/json",
        r#"{"visibility":"world"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
