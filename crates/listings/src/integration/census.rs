use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use rt_core::web::null_as_default;
use serde::Deserialize;

use super::client;
use crate::application::ports::Geocoder;
use crate::domain::{ListingError, Place, upper};

const CENSUS_GEOCODE_URL: &str =
    "https://geocoding.geo.census.gov/geocoder/locations/onelineaddress";
const CENSUS_BENCHMARK: &str = "Public_AR_Current";
const MAX_CENSUS_BYTES: usize = 1 << 20;
const CENSUS_TIMEOUT: Duration = Duration::from_secs(10);

pub struct CensusGeocoder {
    base_url: String,
    client: reqwest::Client,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Reply {
    #[serde(deserialize_with = "null_as_default")]
    result: Matches,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Matches {
    #[serde(deserialize_with = "null_as_default")]
    address_matches: Vec<Match>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Match {
    #[serde(deserialize_with = "null_as_default")]
    matched_address: String,
    #[serde(deserialize_with = "null_as_default")]
    coordinates: Point,
    #[serde(deserialize_with = "null_as_default")]
    address_components: Components,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Point {
    #[serde(deserialize_with = "null_as_default")]
    x: f64,
    #[serde(deserialize_with = "null_as_default")]
    y: f64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Components {
    #[serde(deserialize_with = "null_as_default")]
    city: String,
    #[serde(deserialize_with = "null_as_default")]
    state: String,
    #[serde(deserialize_with = "null_as_default")]
    zip: String,
}

impl CensusGeocoder {
    pub fn new() -> Self {
        Self::with_base_url(CENSUS_GEOCODE_URL)
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            client: client::build(client::builder(CENSUS_TIMEOUT)),
        }
    }

    async fn first_match(&self, address: &str) -> anyhow::Result<Option<Match>> {
        let query = client::encode_query(&[
            ("address", address),
            ("benchmark", CENSUS_BENCHMARK),
            ("format", "json"),
        ]);
        let response = self
            .client
            .get(format!("{}?{query}", self.base_url))
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await?;
        let status = response.status();
        anyhow::ensure!(
            status == reqwest::StatusCode::OK,
            "unexpected status {}",
            status.as_u16()
        );
        let body = client::read_limited(response, MAX_CENSUS_BYTES).await?;
        let reply: Reply = client::decode_first(&body)?;
        Ok(reply.result.address_matches.into_iter().next())
    }
}

impl Default for CensusGeocoder {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Geocoder for CensusGeocoder {
    async fn geocode(&self, address: &str) -> Result<Place, ListingError> {
        let found = self
            .first_match(address)
            .await
            .context("census geocode")?
            .filter(|found| found.coordinates.x != 0.0 || found.coordinates.y != 0.0)
            .ok_or(ListingError::NotFound)?;
        let title = found
            .matched_address
            .split(',')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        Ok(Place {
            title,
            city: title_case(&found.address_components.city),
            state: found.address_components.state,
            zip_code: found.address_components.zip,
            latitude: found.coordinates.y,
            longitude: found.coordinates.x,
            address: found.matched_address,
        })
    }
}

fn title_case(value: &str) -> String {
    value
        .to_lowercase()
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                upper(&first.to_string()) + chars.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::{StatusCode, Uri};

    use super::*;

    async fn geocoder(status: StatusCode, body: &'static str) -> CensusGeocoder {
        let app = Router::new().fallback(move |uri: Uri| async move {
            let query = uri.query().unwrap_or_default();
            assert!(query.starts_with("address="), "{query}");
            assert!(query.ends_with("&benchmark=Public_AR_Current&format=json"));
            (status, body)
        });
        CensusGeocoder::with_base_url(client::serve(app).await)
    }

    #[tokio::test]
    async fn reads_the_first_match() {
        let body = r#"{"result":{"addressMatches":[{"matchedAddress":"1234 E MAIN ST, MESA, AZ, 85201",
            "coordinates":{"x":-111.79,"y":33.415},
            "addressComponents":{"city":"MESA","state":"AZ","zip":"85201"}}]}}"#;
        let place = geocoder(StatusCode::OK, body)
            .await
            .geocode("1234 E Main St, Mesa, AZ")
            .await
            .unwrap();
        assert_eq!((place.latitude, place.longitude), (33.415, -111.79));
        assert_eq!((place.city.as_str(), place.state.as_str()), ("Mesa", "AZ"));
        assert_eq!(place.title, "1234 E MAIN ST");
    }

    #[tokio::test]
    async fn no_match_is_not_found() {
        let result = geocoder(StatusCode::OK, r#"{"result":{"addressMatches":[]}}"#)
            .await
            .geocode("nowhere")
            .await;
        assert!(matches!(result, Err(ListingError::NotFound)));
    }

    #[tokio::test]
    async fn a_server_error_is_not_not_found() {
        let result = geocoder(StatusCode::BAD_GATEWAY, "oops")
            .await
            .geocode("x")
            .await;
        assert!(matches!(result, Err(ListingError::Other(_))));
    }
}
