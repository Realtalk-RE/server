use chrono::{DateTime, Datelike, Days, NaiveDate, Utc};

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
