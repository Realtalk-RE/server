use std::collections::HashMap;
use std::fs;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use serde_json::Value;

const API_BASE: &str = "https://api.census.gov/data/2023/acs/acs5";
const ATTEMPTS: u32 = 5;
const STATE_CODES: [u32; 51] = [
    1, 2, 4, 5, 6, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
    29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 44, 45, 46, 47, 48, 49, 50, 51, 53, 54,
    55, 56,
];
const SUMMARY_VARIABLES: [&str; 9] = [
    "B01003_001E",
    "B25064_001E",
    "B25077_001E",
    "B19013_001E",
    "B01002_001E",
    "B25003_001E",
    "B25003_003E",
    "B25002_001E",
    "B25002_003E",
];
const AGE_FIRST: u32 = 3;
const AGE_LAST: u32 = 25;
const FEMALE_OFFSET: u32 = 24;
const AGE_BANDS: [(u32, u32); 4] = [(3, 6), (7, 12), (13, 17), (18, 25)];

#[derive(Default)]
struct Tract {
    values: HashMap<String, f64>,
}

impl Tract {
    fn get(&self, name: &str) -> Option<f64> {
        self.values.get(name).copied().filter(|v| *v >= 0.0)
    }

    fn count(&self, name: &str) -> f64 {
        self.get(name).unwrap_or(0.0)
    }

    fn age_band(&self, first: u32, last: u32) -> f64 {
        (first..=last)
            .map(|code| {
                self.count(&age_variable(code)) + self.count(&age_variable(code + FEMALE_OFFSET))
            })
            .sum()
    }
}

fn age_variable(code: u32) -> String {
    format!("B01001_{code:03}E")
}

fn age_variables() -> Vec<String> {
    (AGE_FIRST..=AGE_LAST)
        .flat_map(|code| [age_variable(code), age_variable(code + FEMALE_OFFSET)])
        .collect()
}

async fn request(
    client: &reqwest::Client,
    key: &str,
    url: &str,
) -> anyhow::Result<Vec<Vec<Value>>> {
    let mut last = anyhow!("no attempt");
    for attempt in 1..=ATTEMPTS {
        match client.get(url).send().await {
            Ok(response) => {
                let status = response.status();
                let body = response.text().await.unwrap_or_default();
                if status.is_success() {
                    match serde_json::from_str(&body) {
                        Ok(rows) => return Ok(rows),
                        Err(_) => {
                            let snippet: String =
                                body.replace(key, "KEY").chars().take(120).collect();
                            last = anyhow!("status {status}, not json: {snippet}");
                        }
                    }
                } else {
                    let snippet: String = body.replace(key, "KEY").chars().take(120).collect();
                    last = anyhow!("status {status}: {snippet}");
                }
            }
            Err(error) => last = anyhow!("{}", error.without_url()),
        }
        tokio::time::sleep(Duration::from_secs(u64::from(attempt) * 2)).await;
    }
    Err(last)
}

async fn load_group(
    client: &reqwest::Client,
    key: &str,
    state: u32,
    variables: &[String],
    tracts: &mut HashMap<String, Tract>,
) -> anyhow::Result<()> {
    let url = format!(
        "{API_BASE}?get={}&for=tract:*&in=state:{state:02}&key={key}",
        variables.join(",")
    );
    let rows = request(client, key, &url).await?;
    let header = rows.first().context("empty census reply")?;
    let names: Vec<String> = header
        .iter()
        .map(|cell| cell.as_str().unwrap_or_default().to_string())
        .collect();
    for row in rows.iter().skip(1) {
        let cell = |name: &str| {
            names
                .iter()
                .position(|n| n == name)
                .and_then(|i| row.get(i))
        };
        let text = |name: &str| {
            cell(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let geoid = format!("{}{}{}", text("state"), text("county"), text("tract"));
        let tract = tracts.entry(geoid).or_default();
        for name in variables {
            if let Some(value) = cell(name)
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<f64>().ok())
            {
                tract.values.insert(name.clone(), value);
            }
        }
    }
    Ok(())
}

struct Centroid {
    latitude: f64,
    longitude: f64,
    land_sqm: f64,
}

fn read_gazetteer(path: &str) -> anyhow::Result<HashMap<String, Centroid>> {
    let text = fs::read_to_string(path).with_context(|| format!("read {path}"))?;
    let mut lines = text.lines();
    let header: Vec<&str> = lines
        .next()
        .context("empty gazetteer")?
        .split('\t')
        .map(str::trim)
        .collect();
    let at = |name: &str| {
        header
            .iter()
            .position(|h| *h == name)
            .ok_or_else(|| anyhow!("gazetteer column {name}"))
    };
    let (geoid, land, lat, lon) = (
        at("GEOID")?,
        at("ALAND")?,
        at("INTPTLAT")?,
        at("INTPTLONG")?,
    );
    let mut out = HashMap::new();
    for line in lines {
        let cells: Vec<&str> = line.split('\t').map(str::trim).collect();
        let parse = |i: usize| cells.get(i).and_then(|s| s.parse::<f64>().ok());
        if let (Some(id), Some(land_sqm), Some(latitude), Some(longitude)) =
            (cells.get(geoid), parse(land), parse(lat), parse(lon))
        {
            out.insert(
                (*id).to_string(),
                Centroid {
                    latitude,
                    longitude,
                    land_sqm,
                },
            );
        }
    }
    Ok(out)
}

fn number(value: Option<f64>) -> String {
    value.map_or_else(String::new, |v| format!("{}", v.round()))
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt().with_target(false).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [gazetteer, output] = args.as_slice() else {
        tracing::error!("usage: censusdata <tract gazetteer .txt> <output .csv>");
        return ExitCode::FAILURE;
    };
    match run(gazetteer, output).await {
        Ok(rows) => {
            tracing::info!(rows, "Wrote census areas");
            ExitCode::SUCCESS
        }
        Err(error) => {
            tracing::error!(%error, "Build census areas");
            ExitCode::FAILURE
        }
    }
}

async fn run(gazetteer: &str, output: &str) -> anyhow::Result<usize> {
    let key = std::env::var("CENSUS_API_KEY").context("CENSUS_API_KEY is not set")?;
    let centroids = read_gazetteer(gazetteer)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()?;
    let summary: Vec<String> = SUMMARY_VARIABLES.iter().map(|v| (*v).to_string()).collect();
    let ages = age_variables();
    let mut tracts: HashMap<String, Tract> = HashMap::new();
    for state in STATE_CODES {
        load_group(&client, &key, state, &summary, &mut tracts).await?;
        load_group(&client, &key, state, &ages, &mut tracts).await?;
        tracing::info!(state, tracts = tracts.len(), "Loaded state");
    }
    let mut keys: Vec<&String> = tracts.keys().collect();
    keys.sort();
    let mut writer = csv::Writer::from_path(output)?;
    writer.write_record([
        "latitude",
        "longitude",
        "land_sqm",
        "people",
        "age_0_17",
        "age_18_34",
        "age_35_59",
        "age_60_up",
        "median_rent",
        "median_value",
        "median_income",
        "median_age",
        "occupied",
        "renters",
        "units",
        "vacant",
    ])?;
    let mut rows = 0;
    for key in keys {
        let (Some(tract), Some(centroid)) = (tracts.get(key), centroids.get(key)) else {
            continue;
        };
        let people = tract.count("B01003_001E");
        if people <= 0.0 || centroid.land_sqm <= 0.0 {
            continue;
        }
        let mut record = vec![
            format!("{:.4}", centroid.latitude),
            format!("{:.4}", centroid.longitude),
            format!("{}", centroid.land_sqm.round()),
            format!("{people}"),
        ];
        for (first, last) in AGE_BANDS {
            record.push(format!("{}", tract.age_band(first, last)));
        }
        record.extend([
            number(tract.get("B25064_001E")),
            number(tract.get("B25077_001E")),
            number(tract.get("B19013_001E")),
            tract
                .get("B01002_001E")
                .map_or_else(String::new, |v| format!("{v}")),
            number(tract.get("B25003_001E")),
            number(tract.get("B25003_003E")),
            number(tract.get("B25002_001E")),
            number(tract.get("B25002_003E")),
        ]);
        writer.write_record(&record)?;
        rows += 1;
    }
    writer.flush()?;
    if rows < 60000 {
        bail!("only {rows} tracts; expected about 85000");
    }
    Ok(rows)
}
