use std::time::Duration;

use async_trait::async_trait;
use rt_core::web::null_as_default;
use serde::Deserialize;

use super::client;
use crate::application::ports::Photos;
use crate::domain::images::{allow_image_hosts, check_image_url};

const BRIDGE_BASE_URL: &str = "https://api.bridgedataoutput.com/api/v2/OData";
const BRIDGE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_BRIDGE_BYTES: usize = 1 << 20;
const BRIDGE_HOST_SUFFIX: &str = "bridgedataoutput.com";
const NOT_OFFERED: &str = "the listing page offers no photo";

#[derive(Clone, Default)]
pub struct BridgeConfig {
    pub token: String,
    pub dataset: String,
    pub photo_hosts: Vec<String>,
}

impl BridgeConfig {
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> Self {
        Self {
            token: lookup("BRIDGE_SERVER_TOKEN").trim().to_string(),
            dataset: lookup("BRIDGE_DATASET_ID").trim().to_string(),
            photo_hosts: lookup("BRIDGE_PHOTO_HOSTS")
                .split(',')
                .map(|host| host.trim().to_lowercase())
                .filter(|host| !host.is_empty())
                .collect(),
        }
    }
}

pub struct BridgePhotos {
    token: String,
    dataset: String,
    base_url: String,
    client: reqwest::Client,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Media {
    #[serde(rename = "MediaURL", deserialize_with = "null_as_default")]
    media_url: String,
    #[serde(rename = "Order", deserialize_with = "null_as_default")]
    order: i64,
    #[serde(rename = "PreferredPhotoYN", deserialize_with = "null_as_default")]
    preferred: bool,
    #[serde(rename = "MediaCategory", deserialize_with = "null_as_default")]
    category: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Property {
    #[serde(rename = "Media", deserialize_with = "null_as_default")]
    media: Vec<Media>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Properties {
    #[serde(deserialize_with = "null_as_default")]
    value: Vec<Property>,
}

impl BridgePhotos {
    pub fn new(config: BridgeConfig) -> Option<Self> {
        Self::with_base_url(config, BRIDGE_BASE_URL)
    }

    pub fn with_base_url(config: BridgeConfig, base_url: impl Into<String>) -> Option<Self> {
        if config.token.is_empty() || config.dataset.is_empty() {
            return None;
        }
        allow_image_hosts(
            std::iter::once(BRIDGE_HOST_SUFFIX)
                .chain(config.photo_hosts.iter().map(String::as_str)),
        );
        Some(Self {
            token: config.token,
            dataset: config.dataset,
            base_url: base_url.into(),
            client: client::build(client::builder(BRIDGE_TIMEOUT)),
        })
    }
}

#[async_trait]
impl Photos for BridgePhotos {
    async fn find_photo(&self, street: &str, zip_code: &str) -> anyhow::Result<String> {
        let street = street.trim();
        anyhow::ensure!(!street.is_empty(), NOT_OFFERED);
        let mut filter = format!("startswith(UnparsedAddress,{})", odata_string(street));
        if !zip_code.is_empty() {
            filter.push_str(" and PostalCode eq ");
            filter.push_str(&odata_string(zip_code));
        }
        let query = client::encode_query(&[
            ("$filter", &filter),
            ("$select", "ListingKey"),
            ("$expand", "Media"),
            ("$top", "1"),
        ]);
        let endpoint = format!(
            "{}/{}/Property?{query}",
            self.base_url,
            client::path_escape(&self.dataset)
        );
        let response = self
            .client
            .get(endpoint)
            .bearer_auth(&self.token)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await?;
        let status = response.status();
        anyhow::ensure!(
            status == reqwest::StatusCode::OK,
            "bridge property photos: unexpected status {}",
            status.as_u16()
        );
        let body = client::read_limited(response, MAX_BRIDGE_BYTES).await?;
        let found: Properties = client::decode_first(&body)?;
        let Some(property) = found.value.into_iter().next() else {
            anyhow::bail!(NOT_OFFERED);
        };
        let image = best_photo(property.media);
        anyhow::ensure!(
            !image.is_empty() && check_image_url(&image).is_ok(),
            NOT_OFFERED
        );
        Ok(image)
    }
}

fn best_photo(media: Vec<Media>) -> String {
    media
        .into_iter()
        .filter(|item| {
            !item.media_url.is_empty()
                && (item.category.is_empty() || item.category.eq_ignore_ascii_case("Photo"))
        })
        .min_by_key(|item| (!item.preferred, item.order))
        .map(|item| item.media_url)
        .unwrap_or_default()
}

fn odata_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::extract::Query;
    use axum::http::{HeaderMap, StatusCode};

    use super::*;

    type Seen = Arc<Mutex<(String, String)>>;

    fn config() -> BridgeConfig {
        BridgeConfig {
            token: "tok".into(),
            dataset: "test".into(),
            photo_hosts: Vec::new(),
        }
    }

    async fn server(status: StatusCode, body: &'static str) -> (BridgePhotos, Seen) {
        let seen = Seen::default();
        let record = seen.clone();
        let app = Router::new().fallback(
            move |headers: HeaderMap, Query(query): Query<HashMap<String, String>>| async move {
                *record.lock().unwrap() = (
                    headers["authorization"].to_str().unwrap().to_string(),
                    query["$filter"].clone(),
                );
                (status, body)
            },
        );
        let photos = BridgePhotos::with_base_url(config(), client::serve(app).await).unwrap();
        (photos, seen)
    }

    #[tokio::test]
    async fn picks_the_preferred_photo() {
        let (photos, seen) = server(
            StatusCode::OK,
            r#"{"value":[{"Media":[
                {"MediaURL":"https://photos.bridgedataoutput.com/b.jpg","Order":2,"MediaCategory":"Photo"},
                {"MediaURL":"https://photos.bridgedataoutput.com/c.jpg","Order":1,"MediaCategory":"Photo","PreferredPhotoYN":true},
                {"MediaURL":"https://photos.bridgedataoutput.com/tour","Order":0,"MediaCategory":"Virtual Tour"}
            ]}]}"#,
        )
        .await;
        let got = photos.find_photo("1234 E Main St", "85201").await.unwrap();
        assert_eq!(got, "https://photos.bridgedataoutput.com/c.jpg");
        let (authorization, filter) = seen.lock().unwrap().clone();
        assert_eq!(authorization, "Bearer tok");
        assert_eq!(
            filter,
            "startswith(UnparsedAddress,'1234 E Main St') and PostalCode eq '85201'"
        );
    }

    #[tokio::test]
    async fn falls_back_to_the_lowest_order() {
        let (photos, _) = server(
            StatusCode::OK,
            r#"{"value":[{"Media":[
                {"MediaURL":"https://photos.bridgedataoutput.com/b.jpg","Order":2},
                {"MediaURL":"https://photos.bridgedataoutput.com/a.jpg","Order":1}
            ]}]}"#,
        )
        .await;
        let got = photos.find_photo("1 Main St", "").await.unwrap();
        assert_eq!(got, "https://photos.bridgedataoutput.com/a.jpg");
    }

    #[tokio::test]
    async fn escapes_quotes_and_reports_no_match() {
        let (photos, seen) = server(StatusCode::OK, r#"{"value":[]}"#).await;
        assert!(photos.find_photo("5 O'Neil Rd", "").await.is_err());
        assert!(seen.lock().unwrap().1.contains("'5 O''Neil Rd'"));
    }

    #[tokio::test]
    async fn rejects_hosts_outside_the_allow_list_and_failed_requests() {
        let (photos, _) = server(
            StatusCode::OK,
            r#"{"value":[{"Media":[{"MediaURL":"https://evil.example.com/a.jpg","Order":1}]}]}"#,
        )
        .await;
        assert!(photos.find_photo("1 Main St", "").await.is_err());
        let (photos, _) = server(StatusCode::UNAUTHORIZED, "{}").await;
        assert!(photos.find_photo("1 Main St", "").await.is_err());
    }

    #[test]
    fn is_off_without_credentials() {
        let only_token = BridgeConfig {
            token: "tok".into(),
            ..BridgeConfig::default()
        };
        let only_dataset = BridgeConfig {
            dataset: "d".into(),
            ..BridgeConfig::default()
        };
        assert!(BridgePhotos::new(only_token).is_none());
        assert!(BridgePhotos::new(only_dataset).is_none());
    }

    #[test]
    fn config_cleans_photo_hosts() {
        let config = BridgeConfig::from_lookup(|name| match name {
            "BRIDGE_PHOTO_HOSTS" => " A.test, ,b.test".into(),
            _ => " x ".into(),
        });
        assert_eq!(config.photo_hosts, ["a.test", "b.test"]);
        assert_eq!((config.token.as_str(), config.dataset.as_str()), ("x", "x"));
    }
}
