use std::sync::Arc;

use axum::Router;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use rt_core::web;
use serde::Serialize;

use crate::application::PlaceFinder;
use crate::domain::{Coordinates, GeoError};

pub struct HttpHandler {
    geo: Arc<dyn PlaceFinder>,
}

impl HttpHandler {
    pub fn new(geo: Arc<dyn PlaceFinder>) -> Self {
        Self { geo }
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/geo/reverse", get(reverse))
        .with_state(handler)
}

#[derive(Serialize)]
struct PlaceView {
    city: String,
    region: String,
    country: String,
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

fn query_value(query: &str, name: &str) -> String {
    query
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

fn parse_number(value: &str) -> Option<f64> {
    let number: f64 = value.parse().ok()?;
    let overflowed = number.is_infinite() && value.bytes().any(|byte| byte.is_ascii_digit());
    (!overflowed).then_some(number)
}

fn parse_coordinates(query: &str) -> Option<Coordinates> {
    Some(Coordinates {
        latitude: parse_number(&query_value(query, "lat"))?,
        longitude: parse_number(&query_value(query, "lon"))?,
    })
}

async fn reverse(State(handler): State<Arc<HttpHandler>>, RawQuery(query): RawQuery) -> Response {
    let Some(at) = parse_coordinates(query.as_deref().unwrap_or_default()) else {
        return web::error(StatusCode::BAD_REQUEST, "lat and lon must be numbers");
    };
    match handler.geo.place_at(at).await {
        Ok(place) => {
            let mut response = web::json(
                StatusCode::OK,
                &PlaceView {
                    city: place.city,
                    region: place.region,
                    country: place.country_code,
                },
            );
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=3600"),
            );
            response
        }
        Err(GeoError::InvalidCoordinates) => {
            web::error(StatusCode::BAD_REQUEST, "lat or lon is out of range")
        }
        Err(GeoError::NoPlace) => web::error(StatusCode::NOT_FOUND, "no town found here"),
        Err(error) => {
            tracing::error!(%error, "Reverse geocode");
            web::error(
                StatusCode::SERVICE_UNAVAILABLE,
                "could not look up your town right now",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use tower::ServiceExt;

    use super::*;
    use crate::domain::Place;

    struct Finder;

    #[async_trait]
    impl PlaceFinder for Finder {
        async fn place_at(&self, at: Coordinates) -> Result<Place, GeoError> {
            match at.latitude as i64 {
                1 => Err(GeoError::InvalidCoordinates),
                2 => Err(GeoError::NoPlace),
                3 => Err(GeoError::Source(anyhow::anyhow!("down"))),
                _ => Ok(Place {
                    city: "Mesa".into(),
                    region: "AZ".into(),
                    country_code: "US".into(),
                }),
            }
        }
    }

    async fn call(target: &str) -> (StatusCode, Option<String>, String) {
        let response = public_routes(Arc::new(HttpHandler::new(Arc::new(Finder))))
            .oneshot(Request::get(target).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let cache = response
            .headers()
            .get(header::CACHE_CONTROL)
            .map(|value| value.to_str().unwrap().to_string());
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, cache, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn answers_like_the_go_handler() {
        let (status, cache, body) = call("/api/v1/geo/reverse?lat=33&lon=-111").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cache.as_deref(), Some("private, max-age=3600"));
        assert_eq!(
            body,
            "{\"city\":\"Mesa\",\"region\":\"AZ\",\"country\":\"US\"}\n"
        );

        let cases = [
            (
                "lat=x&lon=1",
                StatusCode::BAD_REQUEST,
                "lat and lon must be numbers",
            ),
            (
                "lat=1e400&lon=1",
                StatusCode::BAD_REQUEST,
                "lat and lon must be numbers",
            ),
            (
                "lat=1&lon=1",
                StatusCode::BAD_REQUEST,
                "lat or lon is out of range",
            ),
            ("lat=2&lon=1", StatusCode::NOT_FOUND, "no town found here"),
            (
                "lat=3&lon=1",
                StatusCode::SERVICE_UNAVAILABLE,
                "could not look up your town right now",
            ),
        ];
        for (query, expected, message) in cases {
            let (status, cache, body) = call(&format!("/api/v1/geo/reverse?{query}")).await;
            assert_eq!(status, expected, "{query}");
            assert_eq!(cache, None);
            assert_eq!(body, format!("{{\"error\":\"{message}\"}}\n"));
        }
    }
}
