use chrono::{TimeZone, Utc};

use super::{Layer, LayerKind, LayerPoint, paint, points_within, view_reach};

pub const SCHOOLS_LOW: f64 = 20.0;
pub const SCHOOLS_HIGH: f64 = 80.0;
const SCHOOLS_REACH: f64 = 8000.0;
const SCHOOLS_SOURCE: &str = "NCES / U.S. Dept. of Education EDFacts";
const SCHOOLS_SOURCE_URL: &str = "https://educationdata.urban.org/documentation/schools.html";

pub fn parse_school_points(text: &str) -> anyhow::Result<Vec<LayerPoint>> {
    let mut points = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("latitude,") {
            continue;
        }
        let number = index + 1;
        let fields: Vec<&str> = line.split(',').collect();
        anyhow::ensure!(
            fields.len() == 4,
            "schools.csv line {number}: want latitude,longitude,score,tested"
        );
        let (Ok(latitude), Ok(longitude), Ok(value)) =
            (fields[0].parse(), fields[1].parse(), fields[2].parse())
        else {
            anyhow::bail!("schools.csv line {number}: bad numbers");
        };
        points.push(LayerPoint {
            latitude,
            longitude,
            value,
        });
    }
    Ok(points)
}

pub fn school_layer(
    points: &[LayerPoint],
    latitude: f64,
    longitude: f64,
    span: f64,
    grid: usize,
) -> Option<Layer> {
    let reach = view_reach(span, SCHOOLS_REACH);
    let known = points_within(points, latitude, longitude, span, reach);
    if known.len() < 2 {
        return None;
    }
    Some(Layer {
        id: "schools",
        label: "Schools",
        kind: LayerKind::Score,
        values: paint(&known, span, grid, SCHOOLS_LOW, SCHOOLS_HIGH - SCHOOLS_LOW),
        low: SCHOOLS_LOW,
        high: SCHOOLS_HIGH,
        source: SCHOOLS_SOURCE,
        source_url: SCHOOLS_SOURCE_URL,
        as_of: Utc.with_ymd_and_hms(2018, 6, 1, 0, 0, 0).single(),
        zips: known.len(),
    })
}
