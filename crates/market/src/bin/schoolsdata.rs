use std::collections::{BTreeMap, VecDeque};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use rt_core::web::null_as_default;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

const API_BASE: &str = "https://educationdata.urban.org/api/v1/schools";
const DIRECTORY_YEAR: u32 = 2022;
const SCORE_YEAR: u32 = 2018;
const ALL_STUDENTS: &str = "race=99&sex=99&lep=99&homeless=99&migrant=99&disability=99&foster_care=99&military_connected=99&econ_disadvantaged=99";
const ATTEMPTS: u32 = 5;
const STATE_WORKERS: usize = 3;
const STATE_CODES: [u32; 51] = [
    1, 2, 4, 5, 6, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
    29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 44, 45, 46, 47, 48, 49, 50, 51, 53, 54,
    55, 56,
];
const TESTED_GRADES: [u32; 7] = [3, 4, 5, 6, 7, 8, 9];
const MIN_TESTED: f64 = 20.0;

struct School {
    latitude: f64,
    longitude: f64,
    score: f64,
    tested: f64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct DirectoryRow {
    #[serde(rename = "ncessch", deserialize_with = "null_as_default")]
    school: String,
    latitude: Option<f64>,
    longitude: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct AssessmentRow {
    #[serde(rename = "ncessch", deserialize_with = "null_as_default")]
    school: String,
    #[serde(rename = "read_test_num_valid")]
    read_valid: Option<f64>,
    #[serde(rename = "read_test_pct_prof_midpt")]
    read_midpoint: Option<f64>,
    #[serde(rename = "math_test_num_valid")]
    math_valid: Option<f64>,
    #[serde(rename = "math_test_pct_prof_midpt")]
    math_midpoint: Option<f64>,
}

#[derive(Default)]
struct Total {
    weighted: f64,
    tested: f64,
}

impl Total {
    fn add(&mut self, midpoint: Option<f64>, valid: Option<f64>) {
        let usable = |value: Option<f64>| value.filter(|value| *value >= 0.0);
        if let (Some(midpoint), Some(valid)) = (usable(midpoint), usable(valid)) {
            self.weighted += midpoint * valid;
            self.tested += valid;
        }
    }
}

async fn request<T: DeserializeOwned>(client: &reqwest::Client, url: &str) -> anyhow::Result<T> {
    let response = client.get(url).send().await?;
    if response.status() != reqwest::StatusCode::OK {
        bail!("status {}", response.status().as_u16());
    }
    let mut body: Value = serde_json::from_slice(&response.bytes().await?)?;
    let results = body
        .get_mut("results")
        .map(Value::take)
        .ok_or_else(|| anyhow!("unexpected end of JSON input"))?;
    Ok(serde_json::from_value(results)?)
}

async fn fetch<T: DeserializeOwned>(
    client: &reqwest::Client,
    path: &str,
) -> anyhow::Result<Vec<T>> {
    let url = format!("{API_BASE}{path}");
    let mut last = anyhow!("no attempts made");
    for attempt in 1..=ATTEMPTS {
        match request::<Option<Vec<T>>>(client, &url).await {
            Ok(rows) => return Ok(rows.unwrap_or_default()),
            Err(error) => last = error,
        }
        tokio::time::sleep(Duration::from_secs(u64::from(attempt) * 3)).await;
    }
    Err(last).with_context(|| path.to_string())
}

fn score_schools(directory: Vec<DirectoryRow>, assessments: Vec<AssessmentRow>) -> Vec<School> {
    let places: BTreeMap<String, (f64, f64)> = directory
        .into_iter()
        .filter_map(|row| match (row.latitude, row.longitude) {
            (Some(latitude), Some(longitude)) if latitude != 0.0 => {
                Some((row.school, (latitude, longitude)))
            }
            _ => None,
        })
        .collect();
    let mut totals: BTreeMap<String, Total> = BTreeMap::new();
    for row in assessments {
        let total = totals.entry(row.school).or_default();
        total.add(row.read_midpoint, row.read_valid);
        total.add(row.math_midpoint, row.math_valid);
    }
    totals
        .into_iter()
        .filter(|(_, total)| total.tested >= MIN_TESTED)
        .filter_map(|(id, total)| {
            let &(latitude, longitude) = places.get(&id)?;
            Some(School {
                latitude,
                longitude,
                score: total.weighted / total.tested,
                tested: total.tested,
            })
        })
        .collect()
}

async fn load_state(client: &reqwest::Client, code: u32) -> anyhow::Result<Vec<School>> {
    let directory = fetch(
        client,
        &format!("/ccd/directory/{DIRECTORY_YEAR}/?fips={code}"),
    )
    .await?;
    let mut assessments = Vec::new();
    for grade in TESTED_GRADES {
        let path =
            format!("/edfacts/assessments/{SCORE_YEAR}/grade-{grade}/?fips={code}&{ALL_STUDENTS}");
        assessments.extend(fetch::<AssessmentRow>(client, &path).await?);
    }
    Ok(score_schools(directory, assessments))
}

fn write_csv(output: &str, schools: &[School]) -> anyhow::Result<()> {
    let mut writer = csv::Writer::from_path(output)?;
    writer.write_record(["latitude", "longitude", "score", "tested"])?;
    for school in schools {
        writer.write_record([
            format!("{:.4}", school.latitude),
            format!("{:.4}", school.longitude),
            format!("{:.1}", school.score),
            format!("{:.0}", school.tested),
        ])?;
    }
    writer.flush()?;
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let arguments: Vec<String> = std::env::args().collect();
    let [_, output] = arguments.as_slice() else {
        tracing::error!("usage: schoolsdata <output.csv>");
        return ExitCode::FAILURE;
    };
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(3 * 60))
        .user_agent("Go-http-client/1.1")
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            tracing::error!(%error, "build client");
            return ExitCode::FAILURE;
        }
    };

    let queue = Arc::new(Mutex::new(VecDeque::from(STATE_CODES)));
    let all = Arc::new(Mutex::new(Vec::new()));
    let failed = Arc::new(Mutex::new(Vec::new()));
    let mut workers = tokio::task::JoinSet::new();
    for _ in 0..STATE_WORKERS {
        let (queue, all, failed, client) =
            (queue.clone(), all.clone(), failed.clone(), client.clone());
        workers.spawn(async move {
            loop {
                let next = queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front();
                let Some(code) = next else {
                    break;
                };
                match load_state(&client, code).await {
                    Ok(schools) => {
                        tracing::info!(fips = code, schools = schools.len(), "state loaded");
                        all.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .extend(schools);
                    }
                    Err(error) => {
                        tracing::error!(fips = code, error = %format!("{error:#}"), "state failed");
                        failed
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(code);
                    }
                }
            }
        });
    }
    while let Some(worker) = workers.join_next().await {
        if let Err(error) = worker {
            tracing::error!(%error, "worker");
            return ExitCode::FAILURE;
        }
    }

    let failed = failed.lock().unwrap_or_else(PoisonError::into_inner);
    if !failed.is_empty() {
        tracing::error!(failed = ?*failed, "incomplete");
        return ExitCode::FAILURE;
    }
    let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
    all.sort_by(|a, b| {
        a.latitude
            .total_cmp(&b.latitude)
            .then(a.longitude.total_cmp(&b.longitude))
    });
    if let Err(error) = write_csv(output, &all) {
        tracing::error!(%error, "create output");
        return ExitCode::FAILURE;
    }
    tracing::info!(schools = all.len(), "written");
    ExitCode::SUCCESS
}
