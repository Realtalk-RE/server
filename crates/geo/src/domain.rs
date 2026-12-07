const MAX_LATITUDE: f64 = 90.0;
const MAX_LONGITUDE: f64 = 180.0;
const AREA_PRECISION_SCALE: f64 = 100.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Coordinates {
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub city: String,
    pub region: String,
    pub country_code: String,
}

#[derive(Debug, thiserror::Error)]
pub enum GeoError {
    #[error("latitude and longitude are out of range")]
    InvalidCoordinates,
    #[error("no place found for these coordinates")]
    NoPlace,
    #[error("look up place: {0:#}")]
    Source(anyhow::Error),
}

pub fn validate_coordinates(at: Coordinates) -> Result<(), GeoError> {
    let in_range = at.latitude.abs() <= MAX_LATITUDE && at.longitude.abs() <= MAX_LONGITUDE;
    if at.latitude.is_nan() || at.longitude.is_nan() || !in_range {
        return Err(GeoError::InvalidCoordinates);
    }
    Ok(())
}

pub fn round_to_area(at: Coordinates) -> Coordinates {
    let round = |value: f64| (value * AREA_PRECISION_SCALE).round() / AREA_PRECISION_SCALE;
    Coordinates {
        latitude: round(at.latitude),
        longitude: round(at.longitude),
    }
}
