use super::layer::{METERS_PER_DEGREE_LAT, METERS_PER_DEGREE_LON_AT_EQUATOR};

pub const AREA_MIN_RADIUS: f64 = 100.0;
pub const AREA_MAX_RADIUS: f64 = 8000.0;
const NEAREST_REACH: f64 = 5000.0;
const SQUARE_METERS_PER_ACRE: f64 = 4046.8564224;
const AGE_LABELS: [&str; 4] = ["Under 18", "18 to 34", "35 to 59", "60 and older"];
pub const CENSUS_SOURCE: &str =
    "U.S. Census Bureau, American Community Survey 5-year, 2019 to 2023";
pub const CENSUS_SOURCE_URL: &str = "https://www.census.gov/programs-surveys/acs";

#[derive(Debug, Clone, PartialEq)]
pub struct CensusArea {
    pub latitude: f64,
    pub longitude: f64,
    pub land_sqm: f64,
    pub people: f64,
    pub ages: [f64; 4],
    pub median_rent: Option<f64>,
    pub median_value: Option<f64>,
    pub median_income: Option<f64>,
    pub median_age: Option<f64>,
    pub occupied: f64,
    pub renters: f64,
    pub units: f64,
    pub vacant: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgeShare {
    pub label: &'static str,
    pub people: f64,
    pub percent: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AreaSummary {
    pub people: f64,
    pub people_per_acre: f64,
    pub median_rent: Option<f64>,
    pub median_value: Option<f64>,
    pub median_income: Option<f64>,
    pub median_age: Option<f64>,
    pub renter_percent: Option<f64>,
    pub vacancy_percent: Option<f64>,
    pub ages: Vec<AgeShare>,
    pub tracts: usize,
    pub approximate: bool,
}

pub fn parse_census_areas(text: &str) -> anyhow::Result<Vec<CensusArea>> {
    let mut areas = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("latitude,") {
            continue;
        }
        let number = index + 1;
        let fields: Vec<&str> = line.split(',').collect();
        anyhow::ensure!(
            fields.len() == 16,
            "census_areas.csv line {number}: want 16 columns"
        );
        let count = |i: usize| fields[i].parse::<f64>().unwrap_or(0.0);
        let optional = |i: usize| fields[i].parse::<f64>().ok();
        let (Ok(latitude), Ok(longitude)) = (fields[0].parse(), fields[1].parse()) else {
            anyhow::bail!("census_areas.csv line {number}: bad coordinates");
        };
        areas.push(CensusArea {
            latitude,
            longitude,
            land_sqm: count(2),
            people: count(3),
            ages: [count(4), count(5), count(6), count(7)],
            median_rent: optional(8),
            median_value: optional(9),
            median_income: optional(10),
            median_age: optional(11),
            occupied: count(12),
            renters: count(13),
            units: count(14),
            vacant: count(15),
        });
    }
    Ok(areas)
}

fn meters_between(a: (f64, f64), b: (f64, f64)) -> f64 {
    let per_degree_lon = METERS_PER_DEGREE_LON_AT_EQUATOR * a.0.to_radians().cos();
    let dy = (a.0 - b.0) * METERS_PER_DEGREE_LAT;
    let dx = (a.1 - b.1) * per_degree_lon;
    dx.hypot(dy)
}

fn weighted(
    areas: &[&CensusArea],
    weight: fn(&CensusArea) -> f64,
    value: fn(&CensusArea) -> Option<f64>,
) -> Option<f64> {
    let (sum, total) = areas
        .iter()
        .fold((0.0, 0.0), |(sum, total), area| match value(area) {
            Some(v) if weight(area) > 0.0 => (sum + v * weight(area), total + weight(area)),
            _ => (sum, total),
        });
    (total > 0.0).then(|| sum / total)
}

fn percent(part: f64, whole: f64) -> Option<f64> {
    (whole > 0.0).then(|| part / whole * 100.0)
}

pub fn summarize_area(
    areas: &[CensusArea],
    latitude: f64,
    longitude: f64,
    radius: f64,
) -> Option<AreaSummary> {
    let here = (latitude, longitude);
    let distance = |area: &CensusArea| meters_between(here, (area.latitude, area.longitude));
    let mut chosen: Vec<&CensusArea> = areas.iter().filter(|a| distance(a) <= radius).collect();
    let mut approximate = false;
    if chosen.is_empty() {
        let nearest = areas
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .filter(|a| distance(a) <= NEAREST_REACH.max(radius))?;
        chosen.push(nearest);
        approximate = true;
    }
    let people: f64 = chosen.iter().map(|a| a.people).sum();
    let land: f64 = chosen.iter().map(|a| a.land_sqm).sum();
    let ages_total: f64 = chosen.iter().flat_map(|a| a.ages).sum();
    let ages = AGE_LABELS
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let count: f64 = chosen.iter().map(|a| a.ages[i]).sum();
            AgeShare {
                label,
                people: count,
                percent: percent(count, ages_total).unwrap_or(0.0),
            }
        })
        .collect();
    let occupied: f64 = chosen.iter().map(|a| a.occupied).sum();
    let renters: f64 = chosen.iter().map(|a| a.renters).sum();
    let units: f64 = chosen.iter().map(|a| a.units).sum();
    let vacant: f64 = chosen.iter().map(|a| a.vacant).sum();
    Some(AreaSummary {
        people,
        people_per_acre: if land > 0.0 {
            people / (land / SQUARE_METERS_PER_ACRE)
        } else {
            0.0
        },
        median_rent: weighted(&chosen, |a| a.renters, |a| a.median_rent),
        median_value: weighted(&chosen, |a| a.occupied - a.renters, |a| a.median_value),
        median_income: weighted(&chosen, |a| a.occupied, |a| a.median_income),
        median_age: weighted(&chosen, |a| a.people, |a| a.median_age),
        renter_percent: percent(renters, occupied),
        vacancy_percent: percent(vacant, units),
        ages,
        tracts: chosen.len(),
        approximate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "latitude,longitude,land_sqm,people,age_0_17,age_18_34,age_35_59,age_60_up,median_rent,median_value,median_income,median_age,occupied,renters,units,vacant\n\
33.4150,-111.8310,2000000,4000,800,1200,1400,600,1500,400000,80000,35,1500,900,1600,100\n\
33.4200,-111.8300,1000000,2000,200,800,600,400,1800,500000,90000,33,800,600,900,100\n\
34.5000,-112.5000,9000000,500,100,100,200,100,900,200000,50000,45,200,20,260,60\n";

    #[test]
    fn parses_rows_and_skips_the_header() {
        assert_eq!(parse_census_areas(SAMPLE).unwrap().len(), 3);
        assert!(parse_census_areas("1,2,3").is_err());
    }

    #[test]
    fn sums_tracts_inside_the_circle() {
        let areas = parse_census_areas(SAMPLE).unwrap();
        let summary = summarize_area(&areas, 33.4170, -111.8305, 1500.0).unwrap();
        assert_eq!(summary.tracts, 2);
        assert!(!summary.approximate);
        assert_eq!(summary.people, 6000.0);
        let acres = 3_000_000.0 / SQUARE_METERS_PER_ACRE;
        assert!((summary.people_per_acre - 6000.0 / acres).abs() < 1e-9);
        assert_eq!(summary.renter_percent.unwrap().round(), 65.0);
        let rent = summary.median_rent.unwrap();
        assert!((1500.0..1800.0).contains(&rent));
        assert_eq!(
            summary.ages.iter().map(|a| a.percent).sum::<f64>().round(),
            100.0
        );
    }

    #[test]
    fn falls_back_to_the_nearest_tract_when_the_circle_is_between_centroids() {
        let areas = parse_census_areas(SAMPLE).unwrap();
        let summary = summarize_area(&areas, 33.4175, -111.8250, AREA_MIN_RADIUS).unwrap();
        assert_eq!(summary.tracts, 1);
        assert!(summary.approximate);
    }

    #[test]
    fn nothing_far_from_every_tract() {
        let areas = parse_census_areas(SAMPLE).unwrap();
        assert!(summarize_area(&areas, 40.0, -100.0, 1000.0).is_none());
        assert!(summarize_area(&[], 33.4, -111.8, 1000.0).is_none());
    }
}
