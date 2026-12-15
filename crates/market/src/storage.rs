use std::sync::LazyLock;

use crate::application::{CensusDirectory, PlaceDirectory, SchoolDirectory};
use crate::domain::{
    CensusArea, LayerPoint, PlaceEntry, ProfileText, ZipPoint, parse_census_areas, parse_places,
    parse_school_points, parse_zip_points, validate_profiles,
};

const PROFILES_JSON: &str = include_str!("../data/profiles.json");
const ZIP_CENTROIDS_CSV: &str = include_str!("../data/zip_centroids.csv");
const SCHOOLS_CSV: &str = include_str!("../data/schools.csv");
const CENSUS_CSV: &str = include_str!("../data/census_areas.csv");
const PLACES_CSV: &str = include_str!("../data/places.csv");

static SCHOOL_POINTS: LazyLock<Vec<LayerPoint>> = LazyLock::new(|| {
    parse_school_points(SCHOOLS_CSV).unwrap_or_else(|error| {
        tracing::error!(%error, "Load schools");
        Vec::new()
    })
});

static CENSUS_AREAS: LazyLock<Vec<CensusArea>> = LazyLock::new(|| {
    parse_census_areas(CENSUS_CSV).unwrap_or_else(|error| {
        tracing::error!(%error, "Load census areas");
        Vec::new()
    })
});

static PLACES: LazyLock<Vec<PlaceEntry>> = LazyLock::new(|| {
    parse_places(PLACES_CSV).unwrap_or_else(|error| {
        tracing::error!(%error, "Load places");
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

#[derive(Debug, Clone, Copy, Default)]
pub struct EmbeddedCensus;

impl CensusDirectory for EmbeddedCensus {
    fn census_areas(&self) -> &[CensusArea] {
        &CENSUS_AREAS
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EmbeddedPlaces;

impl PlaceDirectory for EmbeddedPlaces {
    fn places(&self) -> &[PlaceEntry] {
        &PLACES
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
    fn census_areas_cover_the_country_and_summarize_a_circle_in_phoenix() {
        let areas = EmbeddedCensus.census_areas();
        assert!(areas.len() >= 60000);
        let center = find_market("PHX").unwrap();
        let summary =
            crate::domain::summarize_area(areas, center.latitude, center.longitude, 1609.344)
                .unwrap();
        assert!(summary.people > 1000.0);
        assert!(summary.people_per_acre > 0.5);
        assert!(summary.median_rent.is_some());
        assert!(summary.ages.iter().map(|a| a.percent).sum::<f64>() > 99.0);
    }

    #[test]
    fn places_cover_the_country() {
        let places = EmbeddedPlaces.places();
        assert!(places.len() >= 30000);
        let hits = crate::domain::search_places(places, "Austin, TX", 3);
        assert_eq!(hits[0].state, "TX");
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
