use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use rt_core::web::null_as_default;
use serde::Deserialize;

use crate::application::FloodSource;
use crate::domain::{FloodZone, flood_risk};

const FEMA_FLOOD_URL: &str =
    "https://hazards.fema.gov/arcgis/rest/services/public/NFHL/MapServer/28/query";
const FEMA_PAGE_SIZE: usize = 2000;
const FEMA_MAX_PAGES: usize = 4;
const FEMA_GENERALIZE: &str = "0.0004";
const FLOOD_REQUEST_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Default, Deserialize)]
#[serde(default)]
struct Attributes {
    #[serde(rename = "SFHA_TF", deserialize_with = "null_as_default")]
    special: String,
    #[serde(rename = "ZONE_SUBTY", deserialize_with = "null_as_default")]
    subtype: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Geometry {
    #[serde(deserialize_with = "null_as_default")]
    rings: Vec<Option<Vec<Option<Vec<f64>>>>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Feature {
    #[serde(deserialize_with = "null_as_default")]
    attributes: Attributes,
    #[serde(deserialize_with = "null_as_default")]
    geometry: Geometry,
}

#[derive(Deserialize)]
struct ServiceError {
    #[serde(default, deserialize_with = "null_as_default")]
    message: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Page {
    #[serde(deserialize_with = "null_as_default")]
    features: Vec<Feature>,
    #[serde(rename = "exceededTransferLimit", deserialize_with = "null_as_default")]
    exceeded: bool,
    error: Option<ServiceError>,
}

fn zone(feature: Feature) -> Option<FloodZone> {
    let risk = flood_risk(&feature.attributes.special, &feature.attributes.subtype);
    let rings: Vec<Vec<[f64; 2]>> = feature
        .geometry
        .rings
        .into_iter()
        .map(|ring| {
            ring.unwrap_or_default()
                .into_iter()
                .flatten()
                .filter_map(|vertex| Some([*vertex.first()?, *vertex.get(1)?]))
                .collect()
        })
        .collect();
    (risk > 0.0 && !rings.is_empty()).then(|| FloodZone::new(risk, rings))
}

pub struct FemaFloodSource {
    base_url: String,
    client: reqwest::Client,
}

impl FemaFloodSource {
    pub fn new(base_url: &str) -> Self {
        let base_url = if base_url.is_empty() {
            FEMA_FLOOD_URL
        } else {
            base_url
        };
        Self {
            base_url: base_url.to_string(),
            client: super::client(FLOOD_REQUEST_TIMEOUT),
        }
    }
}

#[async_trait]
impl FloodSource for FemaFloodSource {
    async fn zones(
        &self,
        west: f64,
        south: f64,
        east: f64,
        north: f64,
    ) -> anyhow::Result<Vec<FloodZone>> {
        let envelope = format!("{west:.5},{south:.5},{east:.5},{north:.5}");
        let page_size = FEMA_PAGE_SIZE.to_string();
        let mut zones = Vec::new();
        for page in 0..FEMA_MAX_PAGES {
            let offset = (page * FEMA_PAGE_SIZE).to_string();
            let query = [
                ("f", "json"),
                ("geometry", envelope.as_str()),
                ("geometryPrecision", "4"),
                ("geometryType", "esriGeometryEnvelope"),
                ("inSR", "4326"),
                ("maxAllowableOffset", FEMA_GENERALIZE),
                ("outFields", "FLD_ZONE,SFHA_TF,ZONE_SUBTY"),
                ("outSR", "4326"),
                ("resultOffset", offset.as_str()),
                ("resultRecordCount", page_size.as_str()),
                ("returnGeometry", "true"),
                ("spatialRel", "esriSpatialRelIntersects"),
                ("where", "1=1"),
            ];
            let response = self
                .client
                .get(&self.base_url)
                .query(&query)
                .send()
                .await
                .context("flood zones")?;
            let status = response.status();
            let body = response
                .bytes()
                .await
                .map_err(anyhow::Error::from)
                .and_then(|bytes| Ok(super::first_json_value::<Page>(&bytes)?));
            let failed =
                |reason: String| anyhow!("flood zones: status {}: {reason}", status.as_u16());
            let body = match body {
                Ok(body) if status == reqwest::StatusCode::OK => body,
                Ok(_) => return Err(failed("<nil>".to_string())),
                Err(error) => return Err(failed(error.to_string())),
            };
            if let Some(error) = body.error {
                bail!("flood zones: {}", error.message);
            }
            zones.extend(body.features.into_iter().filter_map(zone));
            if !body.exceeded {
                break;
            }
        }
        Ok(zones)
    }
}
