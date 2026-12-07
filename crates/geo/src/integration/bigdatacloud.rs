use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::application::PlaceSource;
use crate::domain::{Coordinates, Place};

const BIG_DATA_CLOUD_URL: &str = "https://api.bigdatacloud.net/data/reverse-geocode-client";
const BIG_DATA_CLOUD_TIMEOUT: Duration = Duration::from_secs(5);
const REGION_CODE_SEPARATOR: char = '-';

pub struct BigDataCloudPlaceSource {
    endpoint: String,
    client: reqwest::Client,
}

impl BigDataCloudPlaceSource {
    pub fn new() -> Self {
        Self::with_endpoint(BIG_DATA_CLOUD_URL)
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            client: reqwest::Client::builder()
                .timeout(BIG_DATA_CLOUD_TIMEOUT)
                .build()
                .expect("build BigDataCloud HTTP client"),
        }
    }
}

impl Default for BigDataCloudPlaceSource {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Reply {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    city: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    locality: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    principal_subdivision_code: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    country_code: String,
}

fn region_of(subdivision_code: &str) -> String {
    subdivision_code
        .split_once(REGION_CODE_SEPARATOR)
        .map(|(_, region)| region.to_string())
        .unwrap_or_default()
}

fn place_from(reply: Reply) -> Place {
    let city = if reply.city.is_empty() {
        reply.locality
    } else {
        reply.city
    };
    Place {
        city,
        region: region_of(&reply.principal_subdivision_code),
        country_code: reply.country_code,
    }
}

fn decode_reply(body: &[u8]) -> serde_json::Result<Reply> {
    let mut deserializer = serde_json::Deserializer::from_slice(body);
    Ok(Option::<Reply>::deserialize(&mut deserializer)?.unwrap_or_default())
}

#[async_trait]
impl PlaceSource for BigDataCloudPlaceSource {
    async fn place_at(&self, at: Coordinates) -> anyhow::Result<Place> {
        let url = format!(
            "{}?latitude={}&localityLanguage=en&longitude={}",
            self.endpoint, at.latitude, at.longitude
        );
        let response = self
            .client
            .get(url)
            .send()
            .await
            .context("reverse geocode")?;
        let status = response.status();
        if status != reqwest::StatusCode::OK {
            anyhow::bail!("reverse geocode: status {}", status.as_u16());
        }
        let body = response.bytes().await.context("decode reverse geocode")?;
        Ok(place_from(
            decode_reply(&body).context("decode reverse geocode")?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::extract::RawQuery;
    use axum::routing::get;

    use super::*;

    #[test]
    fn falls_back_to_locality_and_splits_region() {
        let place = place_from(Reply {
            locality: "Tempe".into(),
            principal_subdivision_code: "US-AZ".into(),
            country_code: "US".into(),
            ..Reply::default()
        });
        assert_eq!(
            place,
            Place {
                city: "Tempe".into(),
                region: "AZ".into(),
                country_code: "US".into(),
            }
        );
    }

    #[tokio::test]
    async fn asks_the_endpoint_with_the_coordinates() {
        let app = Router::new().route(
            "/",
            get(|RawQuery(query): RawQuery| async move {
                assert_eq!(
                    query.as_deref(),
                    Some("latitude=33.45&localityLanguage=en&longitude=-112.07")
                );
                r#"{"city":"Phoenix","principalSubdivisionCode":"US-AZ","countryCode":"US"}"#
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });

        let place = BigDataCloudPlaceSource::with_endpoint(endpoint)
            .place_at(Coordinates {
                latitude: 33.45,
                longitude: -112.07,
            })
            .await
            .unwrap();
        assert_eq!(place.city, "Phoenix");
        assert_eq!(place.region, "AZ");
    }
}
