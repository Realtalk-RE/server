use std::collections::BTreeMap;

use super::{Layer, LayerKind, PlacedValue, offset_meters, paint, view_reach};

const CRIME_SOURCE_URL: &str = "https://cde.ucr.cjis.gov/";
const CRIME_MAX_AGENCIES: usize = 40;
const CRIME_REACH: f64 = 20000.0;
const CRIME_MIN_POPULATION: f64 = 1000.0;
const CRIME_MIN_MONTHS: u32 = 6;
const CRIME_RATE_PER_PEOPLE: f64 = 100000.0;
pub const CRIME_LOW: f64 = 500.0;
pub const CRIME_HIGH: f64 = 5000.0;

#[derive(Debug, Clone, PartialEq)]
pub struct CrimeAgency {
    pub ori: String,
    pub name: String,
    pub state: String,
    pub latitude: f64,
    pub longitude: f64,
}

pub type MonthlyCounts = BTreeMap<String, BTreeMap<String, Option<f64>>>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CrimeSummary {
    pub actuals: MonthlyCounts,
    pub population: MonthlyCounts,
}

pub fn annual_rate(name: &str, violent: &CrimeSummary, property: &CrimeSummary) -> Option<f64> {
    let offenses_key = format!("{name} Offenses");
    let violent_months = violent.actuals.get(&offenses_key)?;
    let property_months = property.actuals.get(&offenses_key);
    let populations = violent.population.get(name);
    let (mut offenses, mut people, mut months) = (0.0, 0.0, 0_u32);
    for (month, violent_count) in violent_months {
        let property_count =
            property_months.and_then(|counts| counts.get(month).copied().flatten());
        let population = populations.and_then(|counts| counts.get(month).copied().flatten());
        let (Some(violent_count), Some(property_count), Some(population)) =
            (*violent_count, property_count, population)
        else {
            continue;
        };
        offenses += violent_count + property_count;
        people += population;
        months += 1;
    }
    if months < CRIME_MIN_MONTHS || people <= 0.0 {
        return None;
    }
    let average_population = people / f64::from(months);
    if average_population < CRIME_MIN_POPULATION {
        return None;
    }
    Some(offenses / f64::from(months) * 12.0 / average_population * CRIME_RATE_PER_PEOPLE)
}

pub fn agencies_near(
    agencies: &[CrimeAgency],
    latitude: f64,
    longitude: f64,
    span: f64,
) -> Vec<CrimeAgency> {
    let reach = view_reach(span, CRIME_REACH);
    let mut near: Vec<(f64, &CrimeAgency)> = agencies
        .iter()
        .filter_map(|agency| {
            let (dx, dy) = offset_meters(latitude, longitude, agency.latitude, agency.longitude);
            let distance = dx.hypot(dy);
            (distance <= reach).then_some((distance, agency))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.into_iter()
        .take(CRIME_MAX_AGENCIES)
        .map(|(_, agency)| agency.clone())
        .collect()
}

pub fn crime_layer(known: &[PlacedValue], span: f64, grid: usize) -> Option<Layer> {
    if known.len() < 2 {
        return None;
    }
    Some(Layer {
        id: "crime",
        label: "Crime",
        kind: LayerKind::Rate,
        values: paint(known, span, grid, CRIME_LOW, CRIME_HIGH - CRIME_LOW),
        low: CRIME_LOW,
        high: CRIME_HIGH,
        source: "FBI Crime Data Explorer",
        source_url: CRIME_SOURCE_URL,
        as_of: None,
        zips: known.len(),
    })
}
