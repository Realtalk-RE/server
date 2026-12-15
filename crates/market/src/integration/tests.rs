use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Path, RawQuery};
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::routing::get;
use chrono::{DateTime, TimeZone, Utc};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::zillow::parse_wide;
use super::*;
use crate::application::{
    CensusDirectory, LayerService, PlaceDirectory, ProfileService, RentSource, RentTrender,
    SchoolDirectory, SeriesSource,
};
use crate::domain::*;

const SAMPLE_ZORI: &str =
    "RegionID,SizeRank,RegionName,RegionType,StateName,2026-07-31,2026-08-31,2026-09-30
1,0,\"Phoenix, AZ\",msa,AZ,2100.4,,2140.6
2,1,\"Austin, TX\",msa,TX,2050,2040,2030
";

const SAMPLE_ZIP_CSV: &str = "RegionID,SizeRank,RegionName,RegionType,StateName,State,City,Metro,CountyName,2025-08-31,2025-09-30,2026-08-31,2026-09-30
1,1,85201,zip,AZ,AZ,Mesa,\"Phoenix-Mesa-Chandler, AZ\",Maricopa County,1900,2000,2050,2100
2,2,85203,zip,AZ,AZ,Mesa,\"Phoenix-Mesa-Chandler, AZ\",Maricopa County,,1800,1850,1854
3,3,10001,zip,NY,NY,New York,\"New York-Newark-Jersey City, NY-NJ-PA\",New York County,3000,3100,3200,3300
";

fn month(year: i32, month: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, 1, 0, 0, 0).unwrap()
}

fn point(year: i32, at: u32, value: f64) -> Point {
    Point {
        month: month(year, at),
        value,
    }
}

fn phoenix() -> Market {
    find_market("PHX").unwrap()
}

struct ZipSource(Option<RegionSeries>);

#[async_trait]
impl RentSource for ZipSource {
    async fn metro_rents(&self) -> anyhow::Result<RegionSeries> {
        self.0
            .clone()
            .ok_or_else(|| anyhow::anyhow!("download timed out"))
    }
}

struct Schools(Vec<LayerPoint>);

impl SchoolDirectory for Schools {
    fn school_points(&self) -> &[LayerPoint] {
        &self.0
    }
}

fn service(zips: Vec<ZipPoint>, rents: ZipSource, values: ZipSource) -> LayerService {
    let center = phoenix();
    let schools = [(-0.02, 40.0), (0.02, 60.0)]
        .map(|(offset, value)| LayerPoint {
            latitude: center.latitude,
            longitude: center.longitude + offset,
            value,
        })
        .to_vec();
    LayerService::new(
        zips,
        Arc::new(rents),
        Arc::new(values),
        Arc::new(Schools(schools)),
    )
}

fn empty_service() -> LayerService {
    service(
        Vec::new(),
        ZipSource(Some(RegionSeries::new())),
        ZipSource(Some(RegionSeries::new())),
    )
}

fn zip(code: &str, latitude: f64, longitude: f64) -> ZipPoint {
    ZipPoint {
        zip: code.to_string(),
        latitude,
        longitude,
    }
}

async fn viewport_service() -> LayerService {
    let center = phoenix();
    let places = [
        ("00001", 0.0, -0.05, 2000.0, 1960.0),
        ("00002", 0.0, 0.0, 2000.0, 2040.0),
        ("00003", 0.0, 0.05, 2000.0, 2120.0),
        ("00004", 20.0, 0.0, 1000.0, 1100.0),
        ("00005", 20.0, 0.05, 1000.0, 1090.0),
    ];
    let zips = places
        .iter()
        .map(|place| {
            zip(
                place.0,
                center.latitude + place.1,
                center.longitude + place.2,
            )
        })
        .collect();
    let rents = places
        .iter()
        .map(|place| {
            let series = vec![point(2025, 9, place.3), point(2026, 9, place.4)];
            (place.0.to_string(), series)
        })
        .collect();
    let service = service(zips, ZipSource(Some(rents)), ZipSource(None));
    assert!(service.refresh().await.is_err());
    service
}

struct NoSeries;

#[async_trait]
impl SeriesSource for NoSeries {
    async fn series(&self, _: Market) -> Vec<Point> {
        Vec::new()
    }
}

struct FixedSeries(Vec<Point>);

#[async_trait]
impl SeriesSource for FixedSeries {
    async fn series(&self, market: Market) -> Vec<Point> {
        if market.code == "PHX" {
            self.0.clone()
        } else {
            Vec::new()
        }
    }
}

struct Trender(bool);

#[async_trait]
impl RentTrender for Trender {
    async fn rent_trend(&self, market: Market, _: i64) -> Result<RentTrend, MarketError> {
        if self.0 {
            return Err(MarketError::NoData);
        }
        Ok(RentTrend {
            market,
            points: vec![point(2026, 9, 2140.6)],
        })
    }

    async fn region_trend(&self, place: &str, _: i64) -> Result<RegionTrend, MarketError> {
        if self.0 {
            return Err(MarketError::NoData);
        }
        if place != "Boise, ID" {
            return Err(MarketError::UnknownMarket);
        }
        Ok(RegionTrend {
            region: "Boise City, ID".to_string(),
            points: vec![point(2026, 8, 1890.2), point(2026, 9, 1901.7)],
        })
    }
}

fn routes(no_data: bool, layers: LayerService, profiles: ProfileService) -> Router {
    public_routes(
        Arc::new(HttpHandler::new(Arc::new(Trender(no_data)))),
        Arc::new(LayerHandler::new(Arc::new(layers))),
        Arc::new(ProfileHandler::new(Arc::new(profiles))),
    )
}

fn no_profiles() -> ProfileService {
    ProfileService::new(Vec::new(), Arc::new(NoSeries), Arc::new(NoSeries))
}

fn layer_routes(layers: LayerService) -> Router {
    routes(false, layers, no_profiles())
}

async fn send(app: &Router, path: &str) -> (StatusCode, HeaderMap, String) {
    let request = Request::builder().uri(path).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, headers, String::from_utf8(body.to_vec()).unwrap())
}

fn cache_control(headers: &HeaderMap) -> &str {
    headers
        .get(header::CACHE_CONTROL)
        .map_or("", |value| value.to_str().unwrap())
}

fn parsed(body: &str) -> Value {
    serde_json::from_str(body).unwrap()
}

fn layer<'a>(body: &'a Value, id: &str) -> Option<&'a Value> {
    body["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["id"] == id)
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

#[test]
fn zori_files_are_parsed() {
    let rents = parse_wide(SAMPLE_ZORI.as_bytes(), None, 0).unwrap();
    assert_eq!(rents["Phoenix, AZ"].len(), 2);
    assert_eq!(rents["Phoenix, AZ"][1], point(2026, 9, 2140.6));
    assert_eq!(rents["Austin, TX"].len(), 3);
    assert!(parse_wide("a,b\n1,2\n".as_bytes(), None, 0).is_err());
}

#[test]
fn zip_files_are_filtered_and_trimmed() {
    let keep = |region: &str| region != "10001";
    let series = parse_wide(SAMPLE_ZIP_CSV.as_bytes(), Some(&keep), 3).unwrap();
    assert!(!series.contains_key("10001"));
    let mesa = &series["85201"];
    assert_eq!(mesa.len(), 3);
    assert_eq!(mesa[0].month, month(2025, 9));
    assert_eq!(mesa[2].value, 2100.0);
    assert_eq!(year_over_year(mesa), Some(5.0));
    assert_eq!(year_over_year(&series["85203"]), Some(3.0));
}

#[tokio::test]
async fn zillow_downloads_and_reports_bad_statuses() {
    let base = serve(Router::new().route("/file", get(|| async { SAMPLE_ZORI }))).await;
    let rents = ZillowRentSource::rents()
        .with_url(format!("{base}/file"))
        .metro_rents()
        .await
        .unwrap();
    assert_eq!(rents["Austin, TX"].len(), 3);
    let error = ZillowRentSource::values()
        .with_url(format!("{base}/missing"))
        .metro_rents()
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "download zori: status 404");
}

#[tokio::test]
async fn rent_route() {
    let app = routes(false, empty_service(), no_profiles());
    let (status, headers, body) = send(&app, "/api/v1/markets/phx/rent").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache_control(&headers), "public, max-age=3600");
    assert_eq!(
        body,
        "{\"market\":\"PHX\",\"name\":\"Phoenix\",\"metric\":\"Median rent\",\"source\":\"Zillow Observed Rent Index\",\"source_url\":\"https://www.zillow.com/research/data/\",\"points\":[{\"month\":\"2026-09\",\"value\":2141}]}\n"
    );
    let (status, _, body) = send(&app, "/api/v1/markets/nyc/rent").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, "{\"error\":\"unknown market\"}\n");

    let app = routes(true, empty_service(), no_profiles());
    let (status, _, body) = send(&app, "/api/v1/markets/PHX/rent").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        parsed(&body)["error"],
        "market data is not available right now"
    );
}

#[tokio::test]
async fn place_rent_route() {
    let app = routes(false, empty_service(), no_profiles());
    let (status, headers, body) = send(&app, "/api/v1/rents?place=Boise%2C%20ID&months=12").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache_control(&headers), "public, max-age=3600");
    assert_eq!(
        body,
        "{\"market\":\"Boise City, ID\",\"name\":\"Boise City\",\"metric\":\"Median rent\",\"source\":\"Zillow Observed Rent Index\",\"source_url\":\"https://www.zillow.com/research/data/\",\"points\":[{\"month\":\"2026-08\",\"value\":1890},{\"month\":\"2026-09\",\"value\":1902}]}\n"
    );
    let (status, _, body) = send(&app, "/api/v1/rents?place=Nowhere%2C%20ZZ").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(parsed(&body)["error"], "no rent data for that place");
    let (status, _, _) = send(&app, "/api/v1/rents").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let app = routes(true, empty_service(), no_profiles());
    let (status, _, _) = send(&app, "/api/v1/rents?place=Boise%2C%20ID").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[test]
fn layers_blend_zips_across_the_grid() {
    let center = phoenix();
    let zips = [
        zip("00001", center.latitude, center.longitude - 0.04),
        zip("00002", center.latitude, center.longitude + 0.04),
        zip("00003", center.latitude + 1.0, center.longitude),
    ];
    let series = RegionSeries::from([
        ("00001".to_string(), vec![point(2026, 9, 300000.0)]),
        ("00002".to_string(), vec![point(2026, 9, 600000.0)]),
        ("00003".to_string(), vec![point(2026, 9, 9000000.0)]),
    ]);
    let layer = build_layer(LayerDef::Price, &series, &zips, center).unwrap();
    assert_eq!((layer.zips, layer.kind), (2, LayerKind::Dollars));
    assert_eq!(layer.as_of, Some(month(2026, 9)));
    assert_eq!(layer.values.len(), LAYER_GRID);
    let row = &layer.values[LAYER_GRID / 2];
    assert_eq!((row[0], row[LAYER_GRID - 1]), (0.0, 1.0));
    assert!(row.is_sorted());
    assert!(layer.low >= 300000.0 && layer.high <= 600000.0 && layer.low < layer.high);
    assert!(build_layer(LayerDef::Price, &series, &zips[..1], center).is_none());
}

#[tokio::test]
async fn layers_route_and_refresh() {
    let center = phoenix();
    let zips = vec![
        zip("00001", center.latitude, center.longitude - 0.03),
        zip("00002", center.latitude, center.longitude + 0.03),
    ];
    let rents = RegionSeries::from([
        (
            "00001".to_string(),
            vec![point(2025, 9, 2000.0), point(2026, 9, 2060.0)],
        ),
        (
            "00002".to_string(),
            vec![point(2025, 9, 2000.0), point(2026, 9, 1980.0)],
        ),
    ]);
    let layers = Arc::new(service(zips, ZipSource(Some(rents)), ZipSource(None)));
    let app = public_routes(
        Arc::new(HttpHandler::new(Arc::new(Trender(false)))),
        Arc::new(LayerHandler::new(layers.clone())),
        Arc::new(ProfileHandler::new(Arc::new(no_profiles()))),
    );

    let (status, headers, body) = send(&app, "/api/v1/markets/PHX/layers").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache_control(&headers), "no-store");
    assert_eq!(
        body,
        "{\"area_meters\":9000,\"center\":{\"latitude\":33.4152,\"longitude\":-111.8315},\"grid\":9,\"layers\":[],\"market\":\"PHX\"}\n"
    );

    assert!(layers.refresh().await.is_err());
    let (_, _, body) = send(&app, "/api/v1/markets/phx/layers").await;
    let body = parsed(&body);
    assert_eq!(body["layers"].as_array().unwrap().len(), 1);
    let growth = &body["layers"][0];
    assert_eq!(growth["id"], "rent-growth");
    assert_eq!(growth["low"], json!(-1));
    assert_eq!(growth["high"], json!(3));
    assert_eq!(growth["as_of"], "2026-09");

    let (status, _, _) = send(&app, "/api/v1/markets/NYC/layers").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn viewport_paints_zips_and_falls_back_where_sparse() {
    let service = viewport_service().await;
    let center = phoenix();
    let here = service.layers_in(center.latitude, center.longitude, 20000.0, 16);
    assert_eq!(here.len(), 1);
    assert_eq!(here[0].id, "rent-growth");
    assert_eq!((here[0].values.len(), here[0].zips), (16, 3));
    let row = &here[0].values[8];
    assert!(row[0] < row[15]);
    assert!(row.iter().all(|cell| (0.0..=1.0).contains(cell)));
    assert!(here[0].low < here[0].high);
    assert_eq!(here[0].as_of, Some(month(2026, 9)));

    let there = service.layers_in(center.latitude + 20.0, center.longitude, 20000.0, 8);
    assert_eq!(there.len(), 1);
    assert_eq!((here[0].low, here[0].high), (there[0].low, there[0].high));
    assert!(service.layers_in(-40.0, 100.0, 20000.0, 8).is_empty());
}

#[tokio::test]
async fn viewport_colors_follow_the_zips_nearby() {
    let center = phoenix();
    let mut zips = Vec::new();
    let mut series = RegionSeries::new();
    for index in 0..30 {
        let offset = f64::from(index);
        let near = format!("{index:05}");
        zips.push(zip(
            &near,
            center.latitude,
            center.longitude + (offset - 15.0) * 0.01,
        ));
        series.insert(
            near,
            vec![point(2025, 9, 1000.0), point(2026, 9, 1000.0 + offset)],
        );
        let far = format!("9{index:04}");
        zips.push(zip(
            &far,
            center.latitude + 20.0,
            center.longitude + offset * 0.01,
        ));
        series.insert(
            far,
            vec![
                point(2025, 9, 1000.0),
                point(2026, 9, 1300.0 + offset * 10.0),
            ],
        );
    }
    let service = service(zips, ZipSource(Some(series)), ZipSource(None));
    assert!(service.refresh().await.is_err());
    let here = service.layers_in(center.latitude, center.longitude, 20000.0, 8);
    let there = service.layers_in(center.latitude + 20.0, center.longitude, 20000.0, 8);
    assert!(here[0].high <= 4.0 && there[0].low >= 25.0);
}

#[tokio::test]
async fn viewport_route() {
    let app = layer_routes(viewport_service().await);
    let get = "/api/v1/map/layers?";
    let (status, headers, body) = send(
        &app,
        &format!("{get}lat=33.4152&lon=-111.8315&span=20000&grid=12"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache_control(&headers), "public, max-age=3600");
    let body = parsed(&body);
    assert_eq!(body["grid"], 12);
    assert_eq!(body["span_meters"], json!(20000));
    assert_eq!(body["layers"].as_array().unwrap().len(), 2);
    assert_eq!(body["layers"][0]["id"], "rent-growth");
    assert_eq!(body["layers"][1]["id"], "schools");
    assert_eq!(body["layers"][1]["as_of"], "2018-06");
    assert_eq!(body["layers"][0]["values"].as_array().unwrap().len(), 12);

    let (status, headers, _) = send(&app, &format!("{get}lat=-40&lon=100&span=20000")).await;
    assert_eq!(
        (status, cache_control(&headers)),
        (StatusCode::OK, "no-store")
    );

    let required = "lat, lon and span (meters, 1000 to 200000) are required";
    let grid = "grid must be between 8 and 64";
    for (query, message) in [
        ("span=20000", required),
        ("lat=95&lon=0&span=20000", required),
        ("lat=nan&lon=0&span=20000", required),
        ("lat=33&lon=-111&span=900000", required),
        ("lat=33&lon=-111&span=10", required),
        ("lat=33&lon=-111&span=20000&grid=2", grid),
        ("lat=33&lon=-111&span=20000&grid=big", grid),
        ("grid=65", grid),
    ] {
        let (status, _, body) = send(&app, &format!("{get}{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(parsed(&body)["error"], message, "{query}");
    }
}

fn rectangle(west: f64, south: f64, east: f64, north: f64) -> Value {
    json!([[
        [west, south],
        [east, south],
        [east, north],
        [west, north],
        [west, south]
    ]])
}

fn flood_body() -> String {
    let Market {
        latitude,
        longitude,
        ..
    } = phoenix();
    let feature = |special: &str, subtype: &str, rings: Value| {
        json!({
            "attributes": {"FLD_ZONE": "X", "SFHA_TF": special, "ZONE_SUBTY": subtype},
            "geometry": {"rings": rings}
        })
    };
    json!({"features": [
        feature("T", "", rectangle(longitude, latitude - 1.0, longitude + 1.0, latitude + 1.0)),
        feature(
            "F",
            "0.2 PCT ANNUAL CHANCE FLOOD HAZARD",
            rectangle(longitude - 1.0, latitude - 1.0, longitude, latitude - 0.02)
        ),
        feature(
            "F",
            "AREA OF MINIMAL FLOOD HAZARD",
            rectangle(longitude - 1.0, latitude + 0.02, longitude, latitude + 1.0)
        ),
    ]})
    .to_string()
}

async fn flood_fake(status: StatusCode, body: String) -> (String, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let handler = move || {
        counter.fetch_add(1, Ordering::SeqCst);
        let body = body.clone();
        async move { (status, body) }
    };
    let base = serve(Router::new().route("/query", get(handler))).await;
    (format!("{base}/query"), calls)
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn flood_risk_reads_fema_zones() {
    for (special, subtype, risk) in [
        ("T", "", 1.0),
        ("T", "FLOODWAY", 1.0),
        ("F", "0.2 PCT ANNUAL CHANCE FLOOD HAZARD", 0.2),
        ("F", "AREA WITH REDUCED FLOOD RISK DUE TO LEVEE", 0.2),
        ("F", "1 PCT DEPTH LESS THAN 1 FOOT", 0.25),
        ("F", "AREA OF MINIMAL FLOOD HAZARD", 0.0),
    ] {
        assert_eq!(flood_risk(special, subtype), risk, "{subtype}");
    }
}

#[tokio::test]
async fn flood_layer_scores_cells_and_is_cached() {
    let center = phoenix();
    let (url, calls) = flood_fake(StatusCode::OK, flood_body()).await;
    let service = empty_service().with_flood(Arc::new(FemaFloodSource::new(&url)));
    let mut layers = Vec::new();
    for _ in 0..3 {
        layers.push(
            service
                .flood_layer(center.latitude, center.longitude, 10000.0, 8, WAIT)
                .await
                .unwrap(),
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let layer = &layers[0];
    assert_eq!((layer.id, layer.kind), ("flood", LayerKind::Risk));
    assert_eq!((layer.low, layer.high, layer.as_of), (0.0, 1.0, None));
    assert_eq!(layer.zips, 2);
    assert!(layer.values.iter().all(|row| row[7] == 1.0));
    assert_eq!(layer.values[7][0], 0.2);
    assert_eq!(layer.values[0][0], 0.0);

    let wide = service
        .flood_layer(
            center.latitude,
            center.longitude,
            FLOOD_MAX_SPAN + 1.0,
            8,
            WAIT,
        )
        .await;
    assert!(wide.is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn flood_layer_is_left_out_when_fema_fails() {
    let center = phoenix();
    let (url, _) = flood_fake(StatusCode::INTERNAL_SERVER_ERROR, String::new()).await;
    let service = empty_service().with_flood(Arc::new(FemaFloodSource::new(&url)));
    let layer = service
        .flood_layer(center.latitude, center.longitude, 10000.0, 8, WAIT)
        .await;
    assert!(layer.is_none());
}

#[tokio::test]
async fn viewport_route_includes_flood_only_when_zoomed_in() {
    let (url, _) = flood_fake(StatusCode::OK, flood_body()).await;
    let service = viewport_service()
        .await
        .with_flood(Arc::new(FemaFloodSource::new(&url)));
    let app = layer_routes(service);
    let path = "/api/v1/map/layers?lat=33.4152&lon=-111.8315&grid=8&span=";
    let (_, _, body) = send(&app, &format!("{path}10000")).await;
    let body = parsed(&body);
    let flood = layer(&body, "flood").unwrap();
    assert_eq!(
        (&flood["kind"], &flood["as_of"]),
        (&json!("risk"), &json!(""))
    );
    let (_, _, body) = send(&app, &format!("{path}90000")).await;
    assert!(layer(&parsed(&body), "flood").is_none());
}

fn month_keys(count: i32) -> Vec<String> {
    (0..count)
        .rev()
        .map(|back| add_months(Utc::now(), -back).format("%m-%Y").to_string())
        .collect()
}

fn summary(name: &str, per_month: f64, population: f64, missing: usize) -> CrimeSummary {
    let months = month_keys(13);
    let reported = months.len() - missing;
    let actuals = months
        .iter()
        .enumerate()
        .map(|(index, month)| (month.clone(), (index < reported).then_some(per_month)))
        .collect();
    let populations = months
        .iter()
        .map(|month| (month.clone(), Some(population)))
        .collect();
    CrimeSummary {
        actuals: [(format!("{name} Offenses"), actuals)].into(),
        population: [(name.to_string(), populations)].into(),
    }
}

fn summary_body(name: &str, per_month: f64, population: f64, missing: usize) -> String {
    let summary = summary(name, per_month, population, missing);
    json!({
        "offenses": {"actuals": summary.actuals},
        "populations": {"population": summary.population}
    })
    .to_string()
}

#[test]
fn annual_rate_averages_months_and_skips_missing_ones() {
    let violent = summary("City", 100.0, 100000.0, 1);
    let property = summary("City", 300.0, 100000.0, 3);
    assert_eq!(annual_rate("City", &violent, &property), Some(4800.0));
    let tiny = summary("Tiny", 5.0, 200.0, 0);
    assert_eq!(annual_rate("Tiny", &tiny, &tiny), None);
    let sparse = summary("City", 100.0, 100000.0, 12);
    assert_eq!(annual_rate("City", &sparse, &property), None);
}

struct CrimeFake {
    url: String,
    summaries: Arc<AtomicUsize>,
    keys: Arc<Mutex<Vec<String>>>,
}

async fn crime_fake() -> CrimeFake {
    let center = phoenix();
    let summaries = Arc::new(AtomicUsize::new(0));
    let keys = Arc::new(Mutex::new(Vec::new()));
    let seen = keys.clone();
    let agencies = move |Path(state): Path<String>, headers: HeaderMap| {
        let key = headers["x-api-key"].to_str().unwrap().to_string();
        seen.lock().unwrap().push(key);
        let agency = |ori: &str, name: &str, latitude: f64, longitude: f64| json!({"ori": ori, "agency_name": name, "state_abbr": "AZ", "latitude": latitude, "longitude": longitude});
        let body = if state == "AZ" {
            json!({"MARICOPA": [
                agency("AZ0001", "West PD", center.latitude, center.longitude - 0.05),
                agency("AZ0002", "East PD", center.latitude, center.longitude + 0.05),
                agency("AZ0003", "Tiny PD", center.latitude + 0.01, center.longitude),
                agency("AZ0004", "Nowhere PD", 0.0, 0.0),
            ]})
        } else {
            json!({})
        };
        async move { body.to_string() }
    };
    let counter = summaries.clone();
    let offenses = move |Path((ori, _)): Path<(String, String)>, RawQuery(query): RawQuery| {
        counter.fetch_add(1, Ordering::SeqCst);
        let query = query.unwrap_or_default();
        assert!(query.starts_with("from=") && query.contains("&to="));
        let body = match ori.as_str() {
            "AZ0001" => summary_body("West PD", 100.0, 100000.0, 1),
            "AZ0002" => summary_body("East PD", 400.0, 100000.0, 1),
            _ => summary_body("Tiny PD", 5.0, 200.0, 0),
        };
        async move { body }
    };
    let app = Router::new()
        .route("/agency/byStateAbbr/{state}", get(agencies))
        .route("/summarized/agency/{ori}/{offense}", get(offenses));
    CrimeFake {
        url: serve(app).await,
        summaries,
        keys,
    }
}

async fn with_agencies(service: LayerService, url: &str) -> LayerService {
    let service = service.with_crime(Arc::new(FbiCrimeSource::new(url, "secret-key")));
    service.load_crime_agencies().await;
    service
}

#[tokio::test]
async fn crime_layer_blends_rates_caches_them_and_sends_the_key() {
    let center = phoenix();
    let fake = crime_fake().await;
    let service = with_agencies(empty_service(), &fake.url).await;
    let mut last = None;
    for _ in 0..3 {
        let (layer, complete) = service
            .crime_layer(center.latitude, center.longitude, 20000.0, 16, WAIT)
            .await;
        assert!(complete);
        last = layer;
    }
    let layer = last.unwrap();
    assert_eq!((layer.id, layer.kind), ("crime", LayerKind::Rate));
    assert_eq!(
        (layer.low, layer.high, layer.zips),
        (CRIME_LOW, CRIME_HIGH, 2)
    );
    assert!(layer.values[8][0] < layer.values[8][15]);
    assert_eq!(fake.summaries.load(Ordering::SeqCst), 6);
    assert!(
        fake.keys
            .lock()
            .unwrap()
            .iter()
            .all(|key| key == "secret-key")
    );

    let (nowhere, _) = service.crime_layer(-40.0, 100.0, 20000.0, 8, WAIT).await;
    assert!(nowhere.is_none());
}

#[tokio::test]
async fn crime_layer_is_left_out_when_the_fbi_fails() {
    let app = Router::new().fallback(|| async { StatusCode::FORBIDDEN });
    let url = serve(app).await;
    let service = with_agencies(empty_service(), &url).await;
    let (layer, complete) = service.crime_layer(33.0, -111.0, 20000.0, 8, WAIT).await;
    assert!(layer.is_none() && complete);
}

#[tokio::test]
async fn viewport_route_includes_crime() {
    let fake = crime_fake().await;
    let service = with_agencies(viewport_service().await, &fake.url).await;
    let app = layer_routes(service);
    let (_, headers, body) = send(
        &app,
        "/api/v1/map/layers?lat=33.4152&lon=-111.8315&span=20000&grid=8",
    )
    .await;
    let body = parsed(&body);
    let crime = layer(&body, "crime").unwrap();
    assert_eq!(
        (&crime["kind"], &crime["as_of"]),
        (&json!("rate"), &json!(""))
    );
    assert_eq!(cache_control(&headers), "public, max-age=3600");
}

fn text(code: &str) -> ProfileText {
    ProfileText {
        code: code.to_string(),
        plain: "Read.".to_string(),
        ..ProfileText::default()
    }
}

#[tokio::test]
async fn profiles_use_latest_months_and_year_over_year() {
    let rents = FixedSeries(vec![
        point(2025, 9, 2000.0),
        point(2026, 8, 2050.0),
        point(2026, 9, 2062.0),
    ]);
    let values = FixedSeries(vec![point(2026, 9, 438123.4)]);
    let phoenix = ProfileText {
        property_tax_rate: Some(0.62),
        property_tax_source: "Maricopa County Assessor".to_string(),
        ..text("PHX")
    };
    let profiles = ProfileService::new(
        vec![phoenix, text("LAS")],
        Arc::new(rents),
        Arc::new(values),
    );
    let app = routes(false, empty_service(), profiles);
    let (status, headers, body) = send(&app, "/api/v1/markets/phx").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache_control(&headers), "public, max-age=3600");
    let market = &parsed(&body)["market"];
    assert_eq!(market["name"], "Phoenix");
    assert_eq!(market["median_rent"], 2062);
    assert_eq!(market["rent_month"], "2026-09");
    assert_eq!(market["rent_growth_1y"], json!(3.1));
    assert_eq!(market["median_price"], 438123);
    assert_eq!(market["sources"].as_array().unwrap().len(), 3);
    assert_eq!(market["crime_per_1000"], Value::Null);

    let (_, _, body) = send(&app, "/api/v1/markets").await;
    assert!(body.contains(
        "{\"code\":\"LAS\",\"name\":\"Las Vegas\",\"plain\":\"Read.\",\"median_price\":null,\"median_rent\":null,\"rent_growth_1y\":null,\"property_tax_rate\":null,\"crime_per_1000\":null,\"sources\":[]}"
    ));

    for code in ["NYC", "AUS"] {
        let (status, _, _) = send(&app, &format!("/api/v1/markets/{code}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{code}");
    }
}

struct Census(Vec<CensusArea>);

impl CensusDirectory for Census {
    fn census_areas(&self) -> &[CensusArea] {
        &self.0
    }
}

#[tokio::test]
async fn area_route() {
    let center = phoenix();
    let tract = CensusArea {
        latitude: center.latitude,
        longitude: center.longitude,
        land_sqm: 2_000_000.0,
        people: 4000.0,
        ages: [800.0, 1200.0, 1400.0, 600.0],
        median_rent: Some(1500.0),
        median_value: Some(400000.0),
        median_income: Some(80000.0),
        median_age: Some(35.0),
        occupied: 1500.0,
        renters: 900.0,
        units: 1600.0,
        vacant: 100.0,
    };
    let service = empty_service().with_census(Arc::new(Census(vec![tract])));
    let app = layer_routes(service);
    let base = format!(
        "/api/v1/map/area?lat={}&lon={}",
        center.latitude, center.longitude
    );
    let (status, headers, body) = send(&app, &format!("{base}&radius=800")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache_control(&headers), "public, max-age=3600");
    let body = parsed(&body);
    assert_eq!(body["people"], 4000);
    assert_eq!(body["median_rent"], 1500);
    assert_eq!(body["renter_percent"], json!(60));
    assert_eq!(body["ages"].as_array().unwrap().len(), 4);
    assert_eq!(body["approximate"], false);

    let (status, _, _) = send(&app, &format!("{base}&radius=50")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = send(&app, "/api/v1/map/area?lat=40&lon=-100&radius=800").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

struct Places(Vec<PlaceEntry>);

impl PlaceDirectory for Places {
    fn places(&self) -> &[PlaceEntry] {
        &self.0
    }
}

#[tokio::test]
async fn places_route() {
    let entries =
        parse_places("name,state,latitude,longitude,land_sqm\nAustin,TX,30.2986,-97.7541,845\n")
            .unwrap();
    let service = empty_service().with_places(Arc::new(Places(entries)));
    let app = layer_routes(service);
    let (status, headers, body) = send(&app, "/api/v1/map/places?q=aus").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache_control(&headers), "public, max-age=3600");
    let body = parsed(&body);
    assert_eq!(body["places"][0]["name"], "Austin");
    assert_eq!(body["places"][0]["state"], "TX");
    let (_, _, body) = send(&app, "/api/v1/map/places?q=zz").await;
    assert!(parsed(&body)["places"].as_array().unwrap().is_empty());
}
