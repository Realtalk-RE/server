use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use chrono::Utc;
use rt_core::web::null_as_default;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::application::{Clock, CrimeSource};
use crate::domain::{CrimeAgency, CrimeSummary, MonthlyCounts, add_months, annual_rate};

const CRIME_BASE_URL: &str = "https://api.usa.gov/crime/fbi/cde";
const CRIME_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const CRIME_WINDOW_MONTHS: i32 = 13;
const CRIME_STATES: [&str; 51] = [
    "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "DC", "FL", "GA", "HI", "ID", "IL", "IN", "IA",
    "KS", "KY", "LA", "ME", "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ", "NM",
    "NY", "NC", "ND", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VT", "VA", "WA",
    "WV", "WI", "WY",
];

#[derive(Default, Deserialize)]
#[serde(default)]
struct AgencyRow {
    #[serde(deserialize_with = "null_as_default")]
    ori: String,
    #[serde(rename = "agency_name", deserialize_with = "null_as_default")]
    name: String,
    #[serde(rename = "state_abbr", deserialize_with = "null_as_default")]
    state: String,
    #[serde(deserialize_with = "null_as_default")]
    latitude: f64,
    #[serde(deserialize_with = "null_as_default")]
    longitude: f64,
}

type Counties = BTreeMap<String, Option<Vec<AgencyRow>>>;
type RawCounts = BTreeMap<String, Option<BTreeMap<String, Option<f64>>>>;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Offenses {
    #[serde(deserialize_with = "null_as_default")]
    actuals: RawCounts,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Populations {
    #[serde(deserialize_with = "null_as_default")]
    population: RawCounts,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SummaryBody {
    #[serde(deserialize_with = "null_as_default")]
    offenses: Offenses,
    #[serde(deserialize_with = "null_as_default")]
    populations: Populations,
}

fn counts(raw: RawCounts) -> MonthlyCounts {
    raw.into_iter()
        .map(|(key, months)| (key, months.unwrap_or_default()))
        .collect()
}

fn path_escape(segment: &str) -> String {
    segment
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.~$&+=:@".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

pub struct FbiCrimeSource {
    base_url: String,
    key: String,
    client: reqwest::Client,
    now: Clock,
}

impl FbiCrimeSource {
    pub fn new(base_url: &str, key: &str) -> Self {
        let base_url = if base_url.is_empty() {
            CRIME_BASE_URL
        } else {
            base_url
        };
        Self {
            base_url: base_url.to_string(),
            key: key.to_string(),
            client: super::client(CRIME_REQUEST_TIMEOUT),
            now: Arc::new(Utc::now),
        }
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        let response = self
            .client
            .get(format!("{}{path}", self.base_url))
            .header("X-Api-Key", &self.key)
            .send()
            .await
            .context("crime request failed")?;
        if response.status() != reqwest::StatusCode::OK {
            bail!("crime request: status {}", response.status().as_u16());
        }
        let body = response.bytes().await.context("crime response")?;
        super::first_json_value(&body).context("crime response")
    }

    async fn summary(&self, agency: &CrimeAgency, offense: &str) -> anyhow::Result<CrimeSummary> {
        let now = (self.now)();
        let from = add_months(now, -(CRIME_WINDOW_MONTHS - 1));
        let path = format!(
            "/summarized/agency/{}/{offense}?from={}&to={}",
            path_escape(&agency.ori),
            from.format("%m-%Y"),
            now.format("%m-%Y"),
        );
        let body: Option<SummaryBody> = self.get(&path).await?;
        let body = body.unwrap_or_default();
        Ok(CrimeSummary {
            actuals: counts(body.offenses.actuals),
            population: counts(body.populations.population),
        })
    }
}

#[async_trait]
impl CrimeSource for FbiCrimeSource {
    async fn agencies(&self) -> anyhow::Result<Vec<CrimeAgency>> {
        let mut agencies = Vec::new();
        let mut failed = Vec::new();
        for state in CRIME_STATES {
            let path = format!("/agency/byStateAbbr/{state}");
            let Ok(body) = self.get::<Option<Counties>>(&path).await else {
                failed.push(state);
                continue;
            };
            let rows = body.unwrap_or_default().into_values().flatten().flatten();
            agencies.extend(
                rows.filter(|row| {
                    !row.ori.is_empty() && (row.latitude != 0.0 || row.longitude != 0.0)
                })
                .map(|row| CrimeAgency {
                    ori: row.ori,
                    name: row.name,
                    state: row.state,
                    latitude: row.latitude,
                    longitude: row.longitude,
                }),
            );
        }
        if agencies.is_empty() {
            bail!(
                "crime agencies: none loaded ({} states failed)",
                failed.len()
            );
        }
        if !failed.is_empty() {
            tracing::warn!(states = %failed.join(","), "Crime agencies missing states");
        }
        Ok(agencies)
    }

    async fn rate(&self, agency: &CrimeAgency) -> anyhow::Result<Option<f64>> {
        let violent = self.summary(agency, "violent-crime").await?;
        let property = self.summary(agency, "property-crime").await?;
        Ok(annual_rate(&agency.name, &violent, &property))
    }
}
