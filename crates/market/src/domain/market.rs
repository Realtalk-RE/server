use chrono::{DateTime, Datelike, Days, NaiveDate, Utc};

use super::RegionSeries;

pub const DEFAULT_MONTHS: i64 = 12;
pub const MAX_MONTHS: i64 = 120;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Market {
    pub code: &'static str,
    pub name: &'static str,
    pub region: &'static str,
    pub latitude: f64,
    pub longitude: f64,
}

const fn market(
    code: &'static str,
    name: &'static str,
    region: &'static str,
    latitude: f64,
    longitude: f64,
) -> Market {
    Market {
        code,
        name,
        region,
        latitude,
        longitude,
    }
}

pub const MARKETS: [Market; 6] = [
    market("PHX", "Phoenix", "Phoenix, AZ", 33.4152, -111.8315),
    market("AUS", "Austin", "Austin, TX", 30.2672, -97.7431),
    market("DFW", "Dallas–Fort Worth", "Dallas, TX", 32.7767, -96.797),
    market("IND", "Indianapolis", "Indianapolis, IN", 39.7684, -86.1581),
    market("LAS", "Las Vegas", "Las Vegas, NV", 36.1699, -115.1398),
    market("DAL", "Dallas", "Dallas, TX", 32.7767, -96.797),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub month: DateTime<Utc>,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RentTrend {
    pub market: Market,
    pub points: Vec<Point>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegionTrend {
    pub region: String,
    pub points: Vec<Point>,
}

pub fn region_for<'a>(regions: &'a RegionSeries, place: &str) -> Option<&'a str> {
    let place = place.trim();
    if let Some((region, _)) = regions.get_key_value(place) {
        return Some(region);
    }
    let (city, state) = place.rsplit_once(", ")?;
    let city = city.trim().to_lowercase();
    let state = state.trim().to_uppercase();
    if city.is_empty() || state.is_empty() {
        return None;
    }
    regions
        .keys()
        .filter(|region| {
            region
                .rsplit_once(", ")
                .is_some_and(|(region_city, region_state)| {
                    let region_city = region_city.to_lowercase();
                    region_state.split('-').any(|s| s == state)
                        && (city.starts_with(&region_city)
                            || region_city.starts_with(&city)
                            || region_city.ends_with(&format!(" {city}")))
                })
        })
        .min_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)))
        .map(String::as_str)
}

#[derive(Debug, thiserror::Error)]
pub enum MarketError {
    #[error("unknown market")]
    UnknownMarket,
    #[error("no market data")]
    NoData,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub fn find_market(code: &str) -> Option<Market> {
    MARKETS.into_iter().find(|market| market.code == code)
}

pub fn parse_code(value: &str) -> Result<Market, MarketError> {
    find_market(&value.trim().to_uppercase()).ok_or(MarketError::UnknownMarket)
}

pub fn clamp_months(months: i64) -> i64 {
    match months {
        ..=0 => DEFAULT_MONTHS,
        1 => 2,
        _ => months.min(MAX_MONTHS),
    }
}

pub fn last_points(points: &[Point], count: usize) -> &[Point] {
    &points[points.len().saturating_sub(count)..]
}

pub fn add_months(at: DateTime<Utc>, months: i32) -> DateTime<Utc> {
    let total = at.year() * 12 + at.month0() as i32 + months;
    NaiveDate::from_ymd_opt(total.div_euclid(12), total.rem_euclid(12) as u32 + 1, 1)
        .and_then(|first| first.checked_add_days(Days::new(u64::from(at.day0()))))
        .map_or(at, |date| date.and_time(at.time()).and_utc())
}

pub fn year_over_year(points: &[Point]) -> Option<f64> {
    let last = points.last()?;
    let target = add_months(last.month, -12);
    points
        .iter()
        .rev()
        .find(|point| point.month == target && point.value > 0.0)
        .map(|point| ((last.value / point.value - 1.0) * 1000.0).round() / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(year: i32, month: u32, day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).unwrap()
    }

    #[test]
    fn codes_are_parsed_and_months_clamped() {
        assert_eq!(parse_code(" phx ").unwrap().name, "Phoenix");
        assert!(matches!(parse_code("NYC"), Err(MarketError::UnknownMarket)));
        for (input, expected) in [(0, DEFAULT_MONTHS), (1, 2), (24, 24), (9999, MAX_MONTHS)] {
            assert_eq!(clamp_months(input), expected);
        }
    }

    #[test]
    fn places_find_their_zillow_metro() {
        let regions = RegionSeries::from(
            [
                "Austin, TX",
                "New York, NY",
                "Portland, OR",
                "Portland, ME",
                "Columbia, SC",
                "Columbus, OH",
                "Urban Honolulu, HI",
            ]
            .map(|name| (name.to_string(), Vec::new())),
        );
        assert_eq!(region_for(&regions, "Austin, TX"), Some("Austin, TX"));
        assert_eq!(region_for(&regions, " austin, tx "), Some("Austin, TX"));
        assert_eq!(
            region_for(&regions, "New York City, NY"),
            Some("New York, NY")
        );
        assert_eq!(region_for(&regions, "Portland, ME"), Some("Portland, ME"));
        assert_eq!(region_for(&regions, "Columbia, SC"), Some("Columbia, SC"));
        assert_eq!(region_for(&regions, "Columbia, OH"), None);
        assert_eq!(
            region_for(&regions, "Honolulu, HI"),
            Some("Urban Honolulu, HI")
        );
        assert_eq!(region_for(&regions, "Toronto, ON"), None);
        assert_eq!(region_for(&regions, "Austin"), None);
        assert_eq!(region_for(&regions, ", TX"), None);
    }

    #[test]
    fn month_arithmetic_overflows_like_go() {
        assert_eq!(add_months(at(2028, 2, 29), -12), at(2027, 3, 1));
        assert_eq!(add_months(at(2026, 3, 31), -1), at(2026, 3, 3));
        assert_eq!(add_months(at(2026, 1, 15), -12), at(2025, 1, 15));
    }

    #[test]
    fn year_over_year_needs_the_month_a_year_ago() {
        let points = [
            Point {
                month: at(2026, 3, 1),
                value: 1.0,
            },
            Point {
                month: at(2026, 9, 1),
                value: 2.0,
            },
        ];
        assert_eq!(year_over_year(&points), None);
    }
}
