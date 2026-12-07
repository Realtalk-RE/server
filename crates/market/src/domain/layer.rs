use std::collections::{HashMap, HashSet};
use std::f64::consts::{PI, SQRT_2};
use std::sync::Arc;

use chrono::{DateTime, Utc};

use super::{Market, Point, year_over_year};

pub const LAYER_GRID: usize = 9;
pub const LAYER_AREA_METERS: f64 = 9000.0;
pub const LAYER_REACH: f64 = 15000.0;
const LAYER_NEIGHBORS: usize = 4;
pub const METERS_PER_DEGREE_LAT: f64 = 110540.0;
pub const METERS_PER_DEGREE_LON_AT_EQUATOR: f64 = 111320.0;

pub const VIEWPORT_MIN_SPAN: f64 = 1000.0;
pub const VIEWPORT_MAX_SPAN: f64 = 200000.0;
pub const VIEWPORT_DEFAULT_GRID: i64 = 32;
pub const VIEWPORT_MIN_GRID: i64 = 8;
pub const VIEWPORT_MAX_GRID: i64 = 64;
const RANGE_LOW_QUANTILE: f64 = 0.02;
const RANGE_HIGH_QUANTILE: f64 = 0.98;
const LOCAL_LOW_QUANTILE: f64 = 0.05;
const LOCAL_HIGH_QUANTILE: f64 = 0.95;
const LOCAL_RANGE_RADIUS: f64 = 100000.0;
const LOCAL_RANGE_MIN_ZIPS: usize = 20;
const VIEWPORT_REACH: f64 = 25000.0;
const VIEWPORT_NEIGHBORS: usize = 4;
const ZILLOW_RESEARCH_URL: &str = "https://www.zillow.com/research/data/";

pub type RegionSeries = HashMap<String, Vec<Point>>;

#[derive(Debug, Clone, PartialEq)]
pub struct ZipPoint {
    pub zip: String,
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    Percent,
    Dollars,
    Risk,
    Score,
    Rate,
}

impl LayerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Percent => "percent",
            Self::Dollars => "dollars",
            Self::Risk => "risk",
            Self::Score => "score",
            Self::Rate => "rate",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: LayerKind,
    pub values: Vec<Vec<f64>>,
    pub low: f64,
    pub high: f64,
    pub source: &'static str,
    pub source_url: &'static str,
    pub as_of: Option<DateTime<Utc>>,
    pub zips: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayerDef {
    RentGrowth,
    Price,
}

pub const LAYER_DEFS: [LayerDef; 2] = [LayerDef::RentGrowth, LayerDef::Price];

impl LayerDef {
    fn id(self) -> &'static str {
        match self {
            Self::RentGrowth => "rent-growth",
            Self::Price => "price",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::RentGrowth => "Rent growth",
            Self::Price => "Median price",
        }
    }

    fn kind(self) -> LayerKind {
        match self {
            Self::RentGrowth => LayerKind::Percent,
            Self::Price => LayerKind::Dollars,
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::RentGrowth => "Zillow Observed Rent Index, by zip, 1-year change",
            Self::Price => "Zillow Home Value Index, by zip",
        }
    }

    fn value(self, series: &[Point]) -> Option<f64> {
        match self {
            Self::RentGrowth => year_over_year(series),
            Self::Price => series
                .last()
                .map(|point| point.value)
                .filter(|value| *value > 0.0 || value.is_nan()),
        }
    }

    pub fn series(self, data: &LayerData) -> &RegionSeries {
        match self {
            Self::RentGrowth => &data.rents,
            Self::Price => &data.values,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LayerData {
    pub rents: Arc<RegionSeries>,
    pub values: Arc<RegionSeries>,
    pub index: Arc<HashMap<LayerDef, LayerIndex>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerPoint {
    pub latitude: f64,
    pub longitude: f64,
    pub value: f64,
}

#[derive(Debug, Clone)]
pub struct LayerIndex {
    pub points: Vec<LayerPoint>,
    pub low: f64,
    pub high: f64,
    pub as_of: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy)]
pub struct PlacedValue {
    pub x: f64,
    pub y: f64,
    pub value: f64,
}

pub fn zip_filter(zips: &[ZipPoint]) -> impl Fn(&str) -> bool + Send + Sync + 'static + use<> {
    let set: HashSet<String> = zips.iter().map(|zip| zip.zip.clone()).collect();
    move |region: &str| set.contains(region)
}

pub fn meters_per_degree_lon(latitude: f64) -> f64 {
    METERS_PER_DEGREE_LON_AT_EQUATOR * (latitude * PI / 180.0).cos()
}

pub fn offset_meters(
    latitude: f64,
    longitude: f64,
    point_latitude: f64,
    point_longitude: f64,
) -> (f64, f64) {
    let dx = (point_longitude - longitude) * meters_per_degree_lon(latitude);
    let dy = (latitude - point_latitude) * METERS_PER_DEGREE_LAT;
    (dx, dy)
}

pub fn view_reach(span: f64, extra: f64) -> f64 {
    span * SQRT_2 / 2.0 + extra
}

pub fn points_within(
    points: &[LayerPoint],
    latitude: f64,
    longitude: f64,
    span: f64,
    reach: f64,
) -> Vec<PlacedValue> {
    points
        .iter()
        .filter_map(|point| {
            let (dx, dy) = offset_meters(latitude, longitude, point.latitude, point.longitude);
            (dx * dx + dy * dy <= reach * reach).then_some(PlacedValue {
                x: dx + span / 2.0,
                y: dy + span / 2.0,
                value: point.value,
            })
        })
        .collect()
}

pub fn grid_values(span: f64, grid: usize, at: impl Fn(f64, f64) -> f64) -> Vec<Vec<f64>> {
    let cell = span / grid as f64;
    (0..grid)
        .map(|row| {
            (0..grid)
                .map(|column| at((column as f64 + 0.5) * cell, (row as f64 + 0.5) * cell))
                .collect()
        })
        .collect()
}

pub fn paint(known: &[PlacedValue], span: f64, grid: usize, low: f64, scale: f64) -> Vec<Vec<f64>> {
    grid_values(span, grid, |x, y| {
        let blended = nearest_blend(known, x, y);
        (((blended - low) / scale).clamp(0.0, 1.0) * 100.0).round() / 100.0
    })
}

fn blend(known: &[PlacedValue], x: f64, y: f64) -> f64 {
    let mut nearest: Vec<(f64, f64)> = known
        .iter()
        .map(|point| {
            let (dx, dy) = (point.x - x, point.y - y);
            (dx * dx + dy * dy, point.value)
        })
        .collect();
    nearest.sort_by(|a, b| a.0.total_cmp(&b.0));
    nearest.truncate(LAYER_NEIGHBORS);
    if nearest[0].0 < 1.0 {
        return nearest[0].1;
    }
    let (mut sum, mut weights) = (0.0, 0.0);
    for (distance, value) in nearest {
        let weight = 1.0 / distance;
        sum += weight * value;
        weights += weight;
    }
    sum / weights
}

pub fn nearest_blend(known: &[PlacedValue], x: f64, y: f64) -> f64 {
    let mut best = [(0.0_f64, 0.0_f64); VIEWPORT_NEIGHBORS];
    let mut filled = 0;
    for candidate in known {
        let (dx, dy) = (candidate.x - x, candidate.y - y);
        let distance = dx * dx + dy * dy;
        if distance < 1.0 {
            return candidate.value;
        }
        if filled < VIEWPORT_NEIGHBORS {
            best[filled] = (distance, candidate.value);
            filled += 1;
            continue;
        }
        let mut worst = 0;
        for index in 1..filled {
            if best[index].0 > best[worst].0 {
                worst = index;
            }
        }
        if distance < best[worst].0 {
            best[worst] = (distance, candidate.value);
        }
    }
    let (mut sum, mut weights) = (0.0, 0.0);
    for (distance, value) in &best[..filled] {
        let weight = 1.0 / distance;
        sum += weight * value;
        weights += weight;
    }
    sum / weights
}

pub fn build_layer(
    def: LayerDef,
    series: &RegionSeries,
    zips: &[ZipPoint],
    market: Market,
) -> Option<Layer> {
    let per_degree_lon = meters_per_degree_lon(market.latitude);
    let mut known = Vec::new();
    let mut as_of = None;
    for zip in zips {
        let x = (zip.longitude - market.longitude) * per_degree_lon + LAYER_AREA_METERS / 2.0;
        let y = (market.latitude - zip.latitude) * METERS_PER_DEGREE_LAT + LAYER_AREA_METERS / 2.0;
        let (dx, dy) = (x - LAYER_AREA_METERS / 2.0, y - LAYER_AREA_METERS / 2.0);
        if dx * dx + dy * dy > LAYER_REACH * LAYER_REACH {
            continue;
        }
        let points = series.get(&zip.zip).map_or(&[][..], Vec::as_slice);
        let Some(value) = def.value(points) else {
            continue;
        };
        known.push(PlacedValue { x, y, value });
        as_of = as_of.max(points.last().map(|point| point.month));
    }
    if known.len() < 2 {
        return None;
    }

    let raw = grid_values(LAYER_AREA_METERS, LAYER_GRID, |x, y| blend(&known, x, y));
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for &value in raw.iter().flatten() {
        low = low.min(value);
        high = high.max(value);
    }
    let values = raw
        .iter()
        .map(|row| {
            row.iter()
                .map(|value| {
                    if high > low {
                        ((value - low) / (high - low) * 100.0).round() / 100.0
                    } else {
                        0.5
                    }
                })
                .collect()
        })
        .collect();
    Some(Layer {
        id: def.id(),
        label: def.label(),
        kind: def.kind(),
        values,
        low,
        high,
        source: def.source(),
        source_url: ZILLOW_RESEARCH_URL,
        as_of,
        zips: known.len(),
    })
}

pub fn build_indexes(zips: &[ZipPoint], data: &LayerData) -> HashMap<LayerDef, LayerIndex> {
    LAYER_DEFS
        .into_iter()
        .filter_map(|def| Some((def, build_index(def, def.series(data), zips)?)))
        .collect()
}

fn build_index(def: LayerDef, series: &RegionSeries, zips: &[ZipPoint]) -> Option<LayerIndex> {
    let mut points = Vec::new();
    let mut as_of = None;
    for zip in zips {
        let zip_series = series.get(&zip.zip).map_or(&[][..], Vec::as_slice);
        let Some(value) = def.value(zip_series) else {
            continue;
        };
        points.push(LayerPoint {
            latitude: zip.latitude,
            longitude: zip.longitude,
            value,
        });
        as_of = as_of.max(zip_series.last().map(|point| point.month));
    }
    if points.len() < 2 {
        return None;
    }
    let mut values: Vec<f64> = points.iter().map(|point| point.value).collect();
    values.sort_by(f64::total_cmp);
    let low = quantile(&values, RANGE_LOW_QUANTILE);
    let mut high = quantile(&values, RANGE_HIGH_QUANTILE);
    if high <= low {
        high = low + 1.0;
    }
    Some(LayerIndex {
        points,
        low,
        high,
        as_of,
    })
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    let position = q * (sorted.len() - 1) as f64;
    let (lower, upper) = (position.floor() as usize, position.ceil() as usize);
    let fraction = position - lower as f64;
    sorted[lower] * (1.0 - fraction) + sorted[upper] * fraction
}

pub fn field_around(
    def: LayerDef,
    index: &LayerIndex,
    latitude: f64,
    longitude: f64,
    span: f64,
    grid: usize,
) -> Option<Layer> {
    let reach = view_reach(span, VIEWPORT_REACH);
    let known = points_within(&index.points, latitude, longitude, span, reach);
    if known.len() < 2 {
        return None;
    }
    let (low, high) =
        local_range(&index.points, latitude, longitude).unwrap_or((index.low, index.high));
    Some(Layer {
        id: def.id(),
        label: def.label(),
        kind: def.kind(),
        values: paint(&known, span, grid, low, high - low),
        low,
        high,
        source: def.source(),
        source_url: ZILLOW_RESEARCH_URL,
        as_of: index.as_of,
        zips: known.len(),
    })
}

fn local_range(points: &[LayerPoint], latitude: f64, longitude: f64) -> Option<(f64, f64)> {
    let mut values: Vec<f64> = points
        .iter()
        .filter(|point| {
            let (dx, dy) = offset_meters(latitude, longitude, point.latitude, point.longitude);
            dx * dx + dy * dy <= LOCAL_RANGE_RADIUS * LOCAL_RANGE_RADIUS
        })
        .map(|point| point.value)
        .collect();
    if values.len() < LOCAL_RANGE_MIN_ZIPS {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let low = quantile(&values, LOCAL_LOW_QUANTILE);
    let high = quantile(&values, LOCAL_HIGH_QUANTILE);
    (high > low).then_some((low, high))
}

pub fn parse_zip_points(text: &str) -> anyhow::Result<Vec<ZipPoint>> {
    let mut points = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("zip,") {
            continue;
        }
        let number = index + 1;
        let fields: Vec<&str> = line.split(',').collect();
        anyhow::ensure!(
            fields.len() == 3 && fields[0].len() == 5,
            "zip_centroids.csv line {number}: want zip,latitude,longitude"
        );
        let (Ok(latitude), Ok(longitude)) = (fields[1].parse(), fields[2].parse()) else {
            anyhow::bail!("zip_centroids.csv line {number}: bad coordinates");
        };
        points.push(ZipPoint {
            zip: fields[0].to_string(),
            latitude,
            longitude,
        });
    }
    Ok(points)
}
