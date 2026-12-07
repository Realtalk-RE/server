use std::collections::HashMap;
use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use rt_core::web::null_as_default;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::client;
use crate::application::ports::SaleSource;
use crate::domain::geography::nearest_market;
use crate::domain::{Listing, ListingError, Market, SEARCH_RADIUS_MILES, Source, first_non_empty};

const RENTCAST_BASE_URL: &str = "https://api.rentcast.io/v1";
const MAX_RENTCAST_BYTES: usize = 4 << 20;
const RENTCAST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Default)]
pub struct RentCastConfig {
    pub api_key: String,
}

impl RentCastConfig {
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> Self {
        Self {
            api_key: lookup("RENTCAST_API_KEY").trim().to_string(),
        }
    }
}

pub struct RentCastSource {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RentCastListing {
    #[serde(deserialize_with = "null_as_default")]
    id: String,
    #[serde(deserialize_with = "null_as_default")]
    formatted_address: String,
    #[serde(rename = "addressLine1", deserialize_with = "null_as_default")]
    address_line1: String,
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
    property_type: String,
    #[serde(deserialize_with = "null_as_default")]
    bedrooms: f64,
    #[serde(deserialize_with = "null_as_default")]
    bathrooms: f64,
    #[serde(deserialize_with = "null_as_default")]
    square_footage: f64,
    #[serde(deserialize_with = "null_as_default")]
    lot_size: f64,
    #[serde(deserialize_with = "null_as_default")]
    price: f64,
    #[serde(deserialize_with = "null_as_default")]
    listed_date: String,
    listing_agent: Option<Contact>,
    listing_office: Option<Contact>,
    #[serde(deserialize_with = "null_as_default")]
    history: HashMap<String, History>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Contact {
    #[serde(deserialize_with = "null_as_default")]
    name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct History {
    #[serde(deserialize_with = "null_as_default")]
    event: String,
    #[serde(deserialize_with = "null_as_default")]
    price: f64,
    #[serde(deserialize_with = "null_as_default")]
    listed_date: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RentReply {
    #[serde(deserialize_with = "null_as_default")]
    rent: f64,
}

enum FetchError {
    NotFound,
    Failed(anyhow::Error),
}

impl FetchError {
    fn context(self, context: &'static str) -> ListingError {
        let cause = match self {
            FetchError::NotFound => anyhow::anyhow!("rentcast: not found"),
            FetchError::Failed(error) => error,
        };
        ListingError::Other(cause.context(context))
    }
}

impl RentCastSource {
    pub fn new(config: RentCastConfig) -> Option<Self> {
        Self::with_base_url(config, RENTCAST_BASE_URL)
    }

    pub fn with_base_url(config: RentCastConfig, base_url: impl Into<String>) -> Option<Self> {
        (!config.api_key.is_empty()).then(|| Self {
            api_key: config.api_key,
            base_url: base_url.into(),
            client: client::build(client::builder(RENTCAST_TIMEOUT)),
        })
    }

    async fn get<T: DeserializeOwned + Default>(&self, path: &str) -> Result<T, FetchError> {
        let failed = |error: reqwest::Error| FetchError::Failed(error.into());
        let response = self
            .client
            .get(format!("{}{path}", self.base_url))
            .header("X-Api-Key", &self.api_key)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(failed)?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(FetchError::NotFound);
        }
        if status != reqwest::StatusCode::OK {
            return Err(FetchError::Failed(anyhow::anyhow!(
                "unexpected status {}",
                status.as_u16()
            )));
        }
        let body = client::read_limited(response, MAX_RENTCAST_BYTES)
            .await
            .map_err(failed)?;
        client::decode_first(&body)
            .context("decode response")
            .map_err(FetchError::Failed)
    }
}

#[async_trait]
impl SaleSource for RentCastSource {
    async fn sale_listings(
        &self,
        market: Market,
        limit: i64,
    ) -> Result<Vec<Listing>, ListingError> {
        let query = client::encode_query(&[
            ("latitude", &format!("{:.6}", market.latitude)),
            ("longitude", &format!("{:.6}", market.longitude)),
            ("radius", &format!("{SEARCH_RADIUS_MILES:.1}")),
            ("status", "Active"),
            ("limit", &limit.to_string()),
        ]);
        let raw: Vec<RentCastListing> = self
            .get(&format!("/listings/sale?{query}"))
            .await
            .map_err(|error| error.context("rentcast sale listings"))?;
        Ok(raw
            .into_iter()
            .filter(|item| !item.id.is_empty() && item.price > 0.0 && item.has_coordinates())
            .map(|item| item.into_listing(market.code))
            .collect())
    }

    async fn sale_listing(&self, id: &str) -> Result<Listing, ListingError> {
        if id == "." || id == ".." {
            return Err(ListingError::NotFound);
        }
        let raw: RentCastListing = match self
            .get(&format!("/listings/sale/{}", client::path_escape(id)))
            .await
        {
            Ok(raw) => raw,
            Err(FetchError::NotFound) => return Err(ListingError::NotFound),
            Err(error) => return Err(error.context("rentcast sale listing")),
        };
        if raw.id.is_empty() {
            return Err(ListingError::NotFound);
        }
        let market = nearest_market(raw.latitude, raw.longitude);
        Ok(raw.into_listing(market.code))
    }

    async fn rent_estimate(&self, listing: &Listing) -> Result<i64, ListingError> {
        let bedrooms = listing.bedrooms.to_string();
        let bathrooms = listing.bathrooms.to_string();
        let square_feet = listing.square_feet.to_string();
        let mut pairs = vec![("address", listing.address.as_str())];
        if !listing.property_type.is_empty() {
            pairs.push(("propertyType", &listing.property_type));
        }
        if listing.bedrooms > 0 {
            pairs.push(("bedrooms", &bedrooms));
        }
        if listing.bathrooms > 0.0 {
            pairs.push(("bathrooms", &bathrooms));
        }
        if listing.square_feet > 0 {
            pairs.push(("squareFootage", &square_feet));
        }
        let reply: RentReply = self
            .get(&format!(
                "/avm/rent/long-term?{}",
                client::encode_query(&pairs)
            ))
            .await
            .map_err(|error| error.context("rentcast rent estimate"))?;
        Ok((reply.rent + 0.5) as i64)
    }

    async fn lookup_address(&self, address: &str) -> Result<Listing, ListingError> {
        let query = client::encode_query(&[("address", address), ("limit", "1")]);
        let active: Vec<RentCastListing> = match self
            .get(&format!("/listings/sale?{query}&status=Active"))
            .await
        {
            Ok(active) => active,
            Err(FetchError::NotFound) => Vec::new(),
            Err(error) => return Err(error.context("rentcast sale listing by address")),
        };
        if let Some(first) = active.into_iter().next()
            && first.has_coordinates()
        {
            let market = nearest_market(first.latitude, first.longitude);
            return Ok(first.into_listing(market.code));
        }

        let records: Vec<RentCastListing> = match self.get(&format!("/properties?{query}")).await {
            Ok(records) => records,
            Err(FetchError::NotFound) => return Err(ListingError::NotFound),
            Err(error) => return Err(error.context("rentcast property by address")),
        };
        let Some(record) = records.into_iter().next().filter(|r| r.has_coordinates()) else {
            return Err(ListingError::NotFound);
        };
        let market = nearest_market(record.latitude, record.longitude);
        let mut property = record.into_listing(market.code);
        property.price = 0;
        property.original_price = 0;
        Ok(property)
    }
}

impl RentCastListing {
    fn has_coordinates(&self) -> bool {
        self.latitude != 0.0 || self.longitude != 0.0
    }

    fn original_price(&self) -> i64 {
        let highest = self
            .history
            .values()
            .filter(|entry| entry.event.is_empty() || entry.event == "Sale Listing")
            .filter(|entry| {
                self.listed_date.is_empty()
                    || entry.listed_date.is_empty()
                    || entry.listed_date == self.listed_date
            })
            .fold(0.0_f64, |highest, entry| highest.max(entry.price));
        if highest > self.price {
            (highest + 0.5) as i64
        } else {
            0
        }
    }

    fn poster_names(&self) -> (String, String) {
        let office = self
            .listing_office
            .as_ref()
            .map(|office| office.name.clone())
            .unwrap_or_default();
        let (name, meta) = match &self.listing_agent {
            Some(agent) if !agent.name.is_empty() => (agent.name.clone(), office),
            _ if !office.is_empty() => (office, String::new()),
            _ => ("Listing agent".to_string(), String::new()),
        };
        let meta = if meta.is_empty() {
            "Listing agent".to_string()
        } else {
            meta
        };
        (name, meta)
    }

    fn into_listing(self, market: &str) -> Listing {
        let original_price = self.original_price();
        let (name, meta) = self.poster_names();
        let mut listing = Listing {
            source: Source::RentCast,
            market: market.to_string(),
            title: first_non_empty(&[&self.address_line1, &self.formatted_address]),
            listing_url: zillow_search_url(&self.formatted_address),
            listing_site: "Zillow".to_string(),
            listed_at: parse_time(&self.listed_date),
            price: (self.price + 0.5) as i64,
            original_price,
            bedrooms: self.bedrooms as i64,
            bathrooms: self.bathrooms,
            square_feet: self.square_footage as i64,
            lot_square_feet: self.lot_size as i64,
            id: self.id,
            address: self.formatted_address,
            city: self.city,
            state: self.state,
            zip_code: self.zip_code,
            latitude: self.latitude,
            longitude: self.longitude,
            property_type: self.property_type,
            ..Listing::default()
        };
        listing.posted_by.name = name;
        listing.posted_by.meta = meta;
        listing
    }
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|parsed| parsed.to_utc())
        .ok()
        .or_else(|| {
            (value.len() == 10)
                .then(|| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
                .flatten()
                .map(|date| date.and_time(NaiveTime::MIN).and_utc())
        })
}

fn zillow_search_url(address: &str) -> String {
    if address.trim().is_empty() {
        return String::new();
    }
    let slug = address.split_whitespace().collect::<Vec<_>>().join("-");
    format!(
        "https://www.zillow.com/homes/{}_rb/",
        client::path_escape(&slug).replace("%2C", ",")
    )
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::{HeaderMap, StatusCode, Uri};

    use super::*;
    use crate::domain::MARKETS;

    const SALE_LISTINGS_JSON: &str = r#"[
      {
        "id": "12-Main-St,-Mesa,-AZ-85201",
        "formattedAddress": "12 Main St, Mesa, AZ 85201",
        "addressLine1": "12 Main St",
        "city": "Mesa", "state": "AZ", "zipCode": "85201",
        "latitude": 33.41, "longitude": -111.83,
        "propertyType": "Single Family",
        "bedrooms": 3, "bathrooms": 2, "squareFootage": 1450, "lotSize": 9148,
        "price": 412500,
        "listedDate": "2026-11-01T00:00:00.000Z",
        "listingAgent": {"name": "Pat Agent"},
        "listingOffice": {"name": "Desert Realty"},
        "history": {
          "2026-11-01": {"event": "Sale Listing", "price": 425000, "listedDate": "2026-11-01T00:00:00.000Z"}
        }
      },
      {"id": "no-price", "formattedAddress": "x", "latitude": 33.4, "longitude": -111.8, "price": 0},
      {"id": "no-coords", "formattedAddress": "y", "price": 100000}
    ]"#;

    async fn source(
        status: StatusCode,
        body: &'static str,
        expect: &'static str,
    ) -> RentCastSource {
        let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap| async move {
            assert_eq!(headers["x-api-key"], "test-key");
            if !expect.is_empty() {
                assert_eq!(uri.to_string(), expect);
            }
            (status, body)
        });
        let config = RentCastConfig {
            api_key: "test-key".into(),
        };
        RentCastSource::with_base_url(config, client::serve(app).await).unwrap()
    }

    #[tokio::test]
    async fn reads_sale_listings() {
        let source = source(
            StatusCode::OK,
            SALE_LISTINGS_JSON,
            "/listings/sale?latitude=33.415200&limit=50&longitude=-111.831500&radius=2.8&status=Active",
        )
        .await;
        let listings = source.sale_listings(MARKETS[4], 50).await.unwrap();
        assert_eq!(listings.len(), 1);
        let got = &listings[0];
        assert_eq!(got.title, "12 Main St");
        assert_eq!((got.price, got.original_price), (412_500, 425_000));
        assert_eq!((got.bedrooms, got.square_feet), (3, 1450));
        assert_eq!((got.market.as_str(), got.source), ("PHX", Source::RentCast));
        assert_eq!(
            got.listing_url,
            "https://www.zillow.com/homes/12-Main-St,-Mesa,-AZ-85201_rb/"
        );
        assert_eq!(got.listing_site, "Zillow");
        assert_eq!(got.posted_by.name, "Pat Agent");
        assert_eq!(got.posted_by.meta, "Desert Realty");
        assert!(got.listed_at.is_some());
    }

    #[tokio::test]
    async fn maps_errors() {
        let missing = source(StatusCode::NOT_FOUND, "", "").await;
        assert!(matches!(
            missing.sale_listing("missing").await,
            Err(ListingError::NotFound)
        ));
        assert!(matches!(
            missing.lookup_address("x").await,
            Err(ListingError::NotFound)
        ));
        let limited = source(StatusCode::TOO_MANY_REQUESTS, "", "").await;
        let error = limited.sale_listings(MARKETS[4], 5).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "rentcast sale listings: unexpected status 429"
        );
    }

    #[tokio::test]
    async fn estimates_rent() {
        let source = source(
            StatusCode::OK,
            r#"{"rent": 2449.6, "rentRangeLow": 2100, "rentRangeHigh": 2800}"#,
            "/avm/rent/long-term?address=12+Main+St%2C+Mesa%2C+AZ+85201&bathrooms=2&bedrooms=3&propertyType=Single+Family&squareFootage=1450",
        )
        .await;
        let listing = Listing {
            address: "12 Main St, Mesa, AZ 85201".into(),
            property_type: "Single Family".into(),
            bedrooms: 3,
            bathrooms: 2.0,
            square_feet: 1450,
            ..Listing::default()
        };
        assert_eq!(source.rent_estimate(&listing).await.unwrap(), 2450);
    }

    #[test]
    fn no_key_means_no_source() {
        assert!(RentCastSource::new(RentCastConfig::default()).is_none());
    }
}
