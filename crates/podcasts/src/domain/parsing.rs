use std::time::Duration;

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub fn parse_iso_duration(value: &str) -> Duration {
    let mut total: u64 = 0;
    let mut number: u64 = 0;
    for character in value.strip_prefix('P').unwrap_or(value).chars() {
        let unit = match character {
            '0'..='9' => {
                number = number
                    .saturating_mul(10)
                    .saturating_add(u64::from(character) - u64::from('0'));
                continue;
            }
            'D' => 24 * 60 * 60,
            'H' => 60 * 60,
            'M' => 60,
            'S' => 1,
            'T' => 0,
            _ => return Duration::ZERO,
        };
        total = total.saturating_add(number.saturating_mul(unit));
        number = 0;
    }
    Duration::from_secs(total)
}

pub fn parse_itunes_duration(value: &str) -> Duration {
    let value = value.trim();
    if value.is_empty() || value.split(':').count() > 3 {
        return Duration::ZERO;
    }
    value
        .split(':')
        .try_fold(0u64, |total, part| {
            let number = u64::try_from(part.parse::<i64>().ok()?).ok()?;
            Some(total.saturating_mul(60).saturating_add(number))
        })
        .map_or(Duration::ZERO, Duration::from_secs)
}

pub fn parse_pub_date(value: &str) -> Option<DateTime<Utc>> {
    let value = value.trim();
    parse_rfc1123(value).or_else(|| parse_rfc3339(value))
}

fn parse_rfc3339(value: &str) -> Option<DateTime<Utc>> {
    if value.as_bytes().get(10) != Some(&b'T') || value.ends_with('z') {
        return None;
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.to_utc())
}

struct Cursor<'a>(&'a str);

impl Cursor<'_> {
    fn name(&mut self, names: &[&str]) -> Option<u32> {
        let head = self.0.get(..3)?;
        let index = names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(head))?;
        self.0 = &self.0[3..];
        u32::try_from(index).ok()
    }

    fn literal(&mut self, expected: char) -> Option<()> {
        self.0 = self.0.strip_prefix(expected)?;
        Some(())
    }

    fn spaces(&mut self) -> Option<()> {
        self.literal(' ')?;
        self.0 = self.0.trim_start_matches(' ');
        Some(())
    }

    fn number(&mut self, minimum: usize, maximum: usize) -> Option<u32> {
        let length = self
            .0
            .bytes()
            .take(maximum)
            .take_while(u8::is_ascii_digit)
            .count();
        if length < minimum {
            return None;
        }
        let (digits, rest) = self.0.split_at(length);
        self.0 = rest;
        digits.parse().ok()
    }

    fn fraction(&mut self) -> u32 {
        let Some(rest) = self.0.strip_prefix(['.', ',']) else {
            return 0;
        };
        let length = rest.bytes().take_while(u8::is_ascii_digit).count();
        if length == 0 {
            return 0;
        }
        let (digits, rest) = rest.split_at(length);
        self.0 = rest;
        format!("{digits:0<9.9}").parse().unwrap_or(0)
    }
}

fn parse_rfc1123(value: &str) -> Option<DateTime<Utc>> {
    let mut cursor = Cursor(value);
    cursor.name(&WEEKDAYS)?;
    cursor.literal(',')?;
    cursor.spaces()?;
    let day = cursor.number(1, 2)?;
    cursor.spaces()?;
    let month = cursor.name(&MONTHS)? + 1;
    cursor.spaces()?;
    let year = i32::try_from(cursor.number(4, 4)?).ok()?;
    cursor.spaces()?;
    let hour = cursor.number(1, 2)?;
    cursor.literal(':')?;
    let minute = cursor.number(2, 2)?;
    cursor.literal(':')?;
    let second = cursor.number(2, 2)?;
    let nanos = cursor.fraction();
    cursor.spaces()?;
    let offset = numeric_offset(cursor.0).or_else(|| abbreviation_offset(cursor.0))?;
    let local =
        NaiveDate::from_ymd_opt(year, month, day)?.and_hms_nano_opt(hour, minute, second, nanos)?;
    Some(local.and_utc() - offset)
}

fn numeric_offset(zone: &str) -> Option<TimeDelta> {
    let (sign, digits) = match zone.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (hours, minutes): (i64, i64) = (digits[..2].parse().ok()?, digits[2..].parse().ok()?);
    (hours <= 24 && minutes <= 60).then(|| TimeDelta::minutes(sign * (hours * 60 + minutes)))
}

fn abbreviation_offset(zone: &str) -> Option<TimeDelta> {
    if let Some(hours) = zone.strip_prefix("GMT") {
        if hours.is_empty() {
            return Some(TimeDelta::zero());
        }
        let hours = signed_hours(hours)?;
        return Some(TimeDelta::hours(hours));
    }
    if zone == "ChST" || zone == "MeST" || signed_hours(zone).is_some() {
        return Some(TimeDelta::zero());
    }
    let uppercase = zone.bytes().all(|byte| byte.is_ascii_uppercase());
    let recognised = match zone.len() {
        3 => true,
        4 => zone.ends_with('T') || zone == "WITA",
        5 => zone.ends_with('T'),
        _ => false,
    };
    (uppercase && recognised).then(TimeDelta::zero)
}

fn signed_hours(value: &str) -> Option<i64> {
    if !value.starts_with(['+', '-']) {
        return None;
    }
    value
        .parse::<i64>()
        .ok()
        .filter(|hours| (-23..=23).contains(hours))
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn parses_itunes_durations() {
        for (value, seconds) in [
            ("2292", 2292),
            ("38:12", 2292),
            ("1:02:05", 3725),
            ("", 0),
            ("abc", 0),
            ("1:2:3:4", 0),
        ] {
            assert_eq!(
                parse_itunes_duration(value),
                Duration::from_secs(seconds),
                "{value}"
            );
        }
    }

    #[test]
    fn parses_publish_dates_like_go_on_a_utc_server() {
        let noon = Utc.with_ymd_and_hms(2026, 11, 10, 12, 0, 0).unwrap();
        for value in [
            "Tue, 10 Nov 2026 12:00:00 +0000",
            "Mon, 10 Nov 2026 12:00:00 GMT",
            "Tue, 10 Nov 2026 12:00:00 EST",
            "Tue, 10 Nov 2026 05:00:00 -0700",
            " 2026-11-10T12:00:00Z ",
        ] {
            assert_eq!(parse_pub_date(value), Some(noon), "{value}");
        }
        assert!(parse_pub_date("Tue, 3 Nov 2026 12:00:00 +0000").is_some());
        for value in ["", "10 Nov 2026", "Tue, 31 Nov 2026 12:00:00 +0000"] {
            assert_eq!(parse_pub_date(value), None, "{value}");
        }
    }

    #[test]
    fn parses_iso_durations() {
        for (value, seconds) in [("PT41M5S", 2465), ("P1DT2H", 93600), ("P0D", 0), ("x", 0)] {
            assert_eq!(parse_iso_duration(value), Duration::from_secs(seconds));
        }
    }
}
