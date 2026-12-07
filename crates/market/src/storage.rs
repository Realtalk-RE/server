use std::sync::LazyLock;

use crate::application::SchoolDirectory;
use crate::domain::{
    LayerPoint, ProfileText, ZipPoint, parse_school_points, parse_zip_points, validate_profiles,
};

const PROFILES_JSON: &str = include_str!("../data/profiles.json");
const ZIP_CENTROIDS_CSV: &str = include_str!("../data/zip_centroids.csv");
const SCHOOLS_CSV: &str = include_str!("../data/schools.csv");

static SCHOOL_POINTS: LazyLock<Vec<LayerPoint>> = LazyLock::new(|| {
    parse_school_points(SCHOOLS_CSV).unwrap_or_else(|error| {
        tracing::error!(%error, "Load schools");
        Vec::new()
    })
});

pub fn default_profiles() -> anyhow::Result<Vec<ProfileText>> {
    let profiles: Vec<ProfileText> = serde_json::from_str(PROFILES_JSON)
        .map_err(|error| anyhow::anyhow!("parse profiles.json: {error}"))?;
    validate_profiles(&profiles)?;
    Ok(profiles)
}

pub fn default_zip_points() -> anyhow::Result<Vec<ZipPoint>> {
    parse_zip_points(ZIP_CENTROIDS_CSV)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EmbeddedSchools;

impl SchoolDirectory for EmbeddedSchools {
    fn school_points(&self) -> &[LayerPoint] {
        &SCHOOL_POINTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        LAYER_REACH, METERS_PER_DEGREE_LAT, METERS_PER_DEGREE_LON_AT_EQUATOR, SCHOOLS_HIGH,
        SCHOOLS_LOW, find_market, school_layer,
    };
    use chrono::Datelike;

    const MENU: [&str; 5] = ["PHX", "AUS", "DFW", "IND", "LAS"];

    #[test]
    fn default_profiles_cover_the_menu() {
        let profiles = default_profiles().unwrap();
        assert!(profiles.iter().all(|profile| !profile.plain.is_empty()));
        for code in MENU {
            assert!(
                profiles.iter().any(|profile| profile.code == code),
                "{code}"
            );
        }
    }

    #[test]
    fn zip_points_cover_the_country_and_every_market() {
        let points = default_zip_points().unwrap();
        assert!(points.len() >= 30000);
        for code in MENU {
            let market = find_market(code).unwrap();
            let near = points
                .iter()
                .filter(|point| {
                    let dy = (point.latitude - market.latitude) * METERS_PER_DEGREE_LAT;
                    let dx =
                        (point.longitude - market.longitude) * METERS_PER_DEGREE_LON_AT_EQUATOR;
                    dx * dx + dy * dy < LAYER_REACH * LAYER_REACH * 2.0
                })
                .count();
            assert!(near >= 2, "{code}");
        }
    }

    #[test]
    fn school_points_cover_the_country() {
        let points = EmbeddedSchools.school_points();
        assert!(points.len() >= 50000);
        assert!(
            points
                .iter()
                .all(|point| (0.0..=100.0).contains(&point.value))
        );
    }

    #[test]
    fn school_layer_paints_scores_around_phoenix() {
        let center = find_market("PHX").unwrap();
        let points = EmbeddedSchools.school_points();
        let layer = school_layer(points, center.latitude, center.longitude, 16000.0, 12).unwrap();
        assert_eq!(layer.id, "schools");
        assert_eq!((layer.low, layer.high), (SCHOOLS_LOW, SCHOOLS_HIGH));
        assert_eq!(layer.as_of.unwrap().year(), 2018);
        let mut spread: Vec<f64> = layer.values.concat();
        assert!(spread.iter().all(|cell| (0.0..=1.0).contains(cell)));
        spread.sort_by(f64::total_cmp);
        spread.dedup();
        assert!(spread.len() >= 5);
        assert!(school_layer(points, 0.0, -140.0, 20000.0, 8).is_none());
    }
}
