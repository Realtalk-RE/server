use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{Market, Point, find_market, year_over_year};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ProfileText {
    pub code: String,
    pub plain: String,
    pub property_tax_rate: Option<f64>,
    pub property_tax_source: String,
    pub crime_per_1000: Option<f64>,
    pub crime_source: String,
}

#[derive(Debug, Clone)]
pub struct Profile {
    pub market: Market,
    pub text: ProfileText,
    pub median_price: f64,
    pub price_month: Option<DateTime<Utc>>,
    pub median_rent: f64,
    pub rent_month: Option<DateTime<Utc>>,
    pub rent_growth_1y: Option<f64>,
}

pub fn validate_profiles(profiles: &[ProfileText]) -> anyhow::Result<()> {
    for (index, profile) in profiles.iter().enumerate() {
        anyhow::ensure!(
            find_market(&profile.code).is_some(),
            "profiles.json entry {index}: unknown market {:?}",
            profile.code
        );
        anyhow::ensure!(
            profile.property_tax_rate.is_some() != profile.property_tax_source.is_empty(),
            "profiles.json entry {index}: property_tax_rate needs a property_tax_source"
        );
        anyhow::ensure!(
            profile.crime_per_1000.is_some() != profile.crime_source.is_empty(),
            "profiles.json entry {index}: crime_per_1000 needs a crime_source"
        );
    }
    Ok(())
}

pub fn build_profile(
    market: Market,
    text: ProfileText,
    rents: &[Point],
    values: &[Point],
) -> Profile {
    let rent = rents.last();
    let value = values.last();
    Profile {
        market,
        text,
        median_price: value.map_or(0.0, |point| point.value),
        price_month: value.map(|point| point.month),
        median_rent: rent.map_or(0.0, |point| point.value),
        rent_month: rent.map(|point| point.month),
        rent_growth_1y: year_over_year(rents),
    }
}
