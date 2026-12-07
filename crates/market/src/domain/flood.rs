use super::{Layer, LayerKind, METERS_PER_DEGREE_LAT, grid_values, meters_per_degree_lon};

pub const FLOOD_MAX_SPAN: f64 = 40000.0;
const FEMA_SOURCE_URL: &str = "https://www.fema.gov/flood-maps/national-flood-hazard-layer";
const FLOOD_HIGH: f64 = 1.0;
const FLOOD_MODERATE: f64 = 0.2;
const FLOOD_SHALLOW: f64 = 0.25;

#[derive(Debug, Clone, PartialEq)]
pub struct FloodZone {
    pub rings: Vec<Vec<[f64; 2]>>,
    pub risk: f64,
    west: f64,
    south: f64,
    east: f64,
    north: f64,
}

impl FloodZone {
    pub fn new(risk: f64, rings: Vec<Vec<[f64; 2]>>) -> Self {
        let mut zone = Self {
            rings: Vec::new(),
            risk,
            west: f64::INFINITY,
            south: f64::INFINITY,
            east: f64::NEG_INFINITY,
            north: f64::NEG_INFINITY,
        };
        for [longitude, latitude] in rings.iter().flatten().copied() {
            zone.west = zone.west.min(longitude);
            zone.east = zone.east.max(longitude);
            zone.south = zone.south.min(latitude);
            zone.north = zone.north.max(latitude);
        }
        zone.rings = rings;
        zone
    }

    fn contains(&self, longitude: f64, latitude: f64) -> bool {
        if longitude < self.west
            || longitude > self.east
            || latitude < self.south
            || latitude > self.north
        {
            return false;
        }
        let mut inside = false;
        for ring in &self.rings {
            let Some(mut previous) = ring.last().copied() else {
                continue;
            };
            for &a in ring {
                let b = previous;
                if (a[1] > latitude) != (b[1] > latitude)
                    && longitude < (b[0] - a[0]) * (latitude - a[1]) / (b[1] - a[1]) + a[0]
                {
                    inside = !inside;
                }
                previous = a;
            }
        }
        inside
    }
}

pub fn flood_risk(special: &str, subtype: &str) -> f64 {
    let subtype = subtype.to_uppercase();
    if special == "T" {
        FLOOD_HIGH
    } else if subtype.contains("0.2 PCT") || subtype.contains("REDUCED FLOOD RISK DUE TO LEVEE") {
        FLOOD_MODERATE
    } else if subtype.contains("1 PCT DEPTH LESS THAN 1 FOOT") {
        FLOOD_SHALLOW
    } else {
        0.0
    }
}

fn flood_field(
    zones: &[FloodZone],
    latitude: f64,
    longitude: f64,
    span: f64,
    grid: usize,
) -> Vec<Vec<f64>> {
    let per_degree_lon = meters_per_degree_lon(latitude);
    grid_values(span, grid, |x, y| {
        let point_longitude = longitude + (x - span / 2.0) / per_degree_lon;
        let point_latitude = latitude - (y - span / 2.0) / METERS_PER_DEGREE_LAT;
        zones.iter().fold(0.0, |risk, zone| {
            if zone.risk > risk && zone.contains(point_longitude, point_latitude) {
                zone.risk
            } else {
                risk
            }
        })
    })
}

pub fn flood_layer(
    zones: &[FloodZone],
    latitude: f64,
    longitude: f64,
    span: f64,
    grid: usize,
) -> Layer {
    Layer {
        id: "flood",
        label: "Flood risk",
        kind: LayerKind::Risk,
        values: flood_field(zones, latitude, longitude, span, grid),
        low: 0.0,
        high: 1.0,
        source: "FEMA National Flood Hazard Layer",
        source_url: FEMA_SOURCE_URL,
        as_of: None,
        zips: zones.len(),
    }
}
