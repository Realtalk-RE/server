use super::{MARKET_REACH_MILES, MARKETS, Market};

const EARTH_RADIUS_MILES: f64 = 3958.8;

fn squared_degrees(market: &Market, latitude: f64, longitude: f64) -> f64 {
    let d_lat = market.latitude - latitude;
    let d_lon = market.longitude - longitude;
    d_lat * d_lat + d_lon * d_lon
}

pub fn nearest_market(latitude: f64, longitude: f64) -> Market {
    MARKETS[1..].iter().fold(MARKETS[0], |best, candidate| {
        if squared_degrees(candidate, latitude, longitude)
            < squared_degrees(&best, latitude, longitude)
        {
            *candidate
        } else {
            best
        }
    })
}

fn miles_between(from: (f64, f64), to: (f64, f64)) -> f64 {
    let d_lat = (to.0 - from.0).to_radians();
    let d_lon = (to.1 - from.1).to_radians();
    let h = (d_lat / 2.0).sin() * (d_lat / 2.0).sin()
        + from.0.to_radians().cos()
            * to.0.to_radians().cos()
            * (d_lon / 2.0).sin()
            * (d_lon / 2.0).sin();
    2.0 * EARTH_RADIUS_MILES * h.sqrt().asin()
}

pub fn market_near(latitude: f64, longitude: f64) -> Option<Market> {
    if latitude == 0.0 && longitude == 0.0 {
        return None;
    }
    let market = nearest_market(latitude, longitude);
    let miles = miles_between((latitude, longitude), (market.latitude, market.longitude));
    (miles <= MARKET_REACH_MILES).then_some(market)
}

pub fn covered_market_names() -> String {
    let names = MARKETS.map(|market| market.name);
    format!(
        "{} and {}",
        names[..names.len() - 1].join(", "),
        names[names.len() - 1]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_covered_markets_in_code_order() {
        assert_eq!(
            covered_market_names(),
            "Austin, Dallas–Fort Worth, Indianapolis, Las Vegas and Phoenix"
        );
    }

    #[test]
    fn finds_markets_within_reach() {
        assert_eq!(market_near(33.415, -111.79).unwrap().code, "PHX");
        assert!(market_near(47.6062, -122.3321).is_none());
        assert!(market_near(0.0, 0.0).is_none());
    }
}
