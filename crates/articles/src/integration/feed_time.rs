use std::sync::LazyLock;

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone, Utc};
use regex::{Captures, Regex};

const RFC1123: &str = concat!(
    r"^(?i:mon|tue|wed|thu|fri|sat|sun), *(?P<day>[0-9]{2}) +",
    r"(?P<month>(?i:jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)) +",
    r"(?P<year>[0-9]{4}) +",
    r"(?P<hour>[0-9]{1,2}):(?P<minute>[0-9]{2}):(?P<second>[0-9]{2})(?P<fraction>[.,][0-9]+)? +",
    r"(?:(?P<offset>[+-][0-9]{4})|(?P<zone>GMT[+-][0-9]{1,2}|ChST|MeST|WITA|UTC|[A-Z]{3}|[A-Z]{2,3}T|[A-Z]{4}T|[+-][0-9]{2}))$"
);

const RFC3339: &str = concat!(
    r"^(?P<year>[0-9]{4})-(?P<month>[0-9]{2})-(?P<day>[0-9]{2})T",
    r"(?P<hour>[0-9]{1,2}):(?P<minute>[0-9]{2}):(?P<second>[0-9]{2})(?P<fraction>[.,][0-9]+)?",
    r"(?:Z|(?P<offset>[+-][0-9]{2}:[0-9]{2}))$"
);

static RFC1123_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(RFC1123).expect("RFC1123 pattern"));
static RFC3339_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(RFC3339).expect("RFC3339 pattern"));

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

fn number(captures: &Captures<'_>, name: &str) -> Option<u32> {
    captures.name(name)?.as_str().parse().ok()
}

fn offset_seconds(captures: &Captures<'_>) -> Option<i32> {
    if let Some(offset) = captures.name("offset") {
        let digits: String = offset.as_str()[1..].replace(':', "");
        let hours: i32 = digits.get(..2)?.parse().ok()?;
        let minutes: i32 = digits.get(2..)?.parse().ok()?;
        let seconds = hours * 3600 + minutes * 60;
        return Some(if offset.as_str().starts_with('-') {
            -seconds
        } else {
            seconds
        });
    }
    let hours = captures
        .name("zone")
        .and_then(|zone| zone.as_str().strip_prefix("GMT"))
        .and_then(|hours| hours.parse::<i32>().ok());
    Some(hours.unwrap_or(0) * 3600)
}

fn instant(captures: &Captures<'_>, month: u32) -> Option<DateTime<Utc>> {
    let year = captures.name("year")?.as_str().parse().ok()?;
    let date = NaiveDate::from_ymd_opt(year, month, number(captures, "day")?)?;
    let nanos = captures.name("fraction").map_or(Some(0), |fraction| {
        let digits: String = fraction.as_str()[1..].chars().take(9).collect();
        format!("{digits:0<9}").parse().ok()
    })?;
    let time = date.and_hms_nano_opt(
        number(captures, "hour")?,
        number(captures, "minute")?,
        number(captures, "second")?,
        nanos,
    )?;
    FixedOffset::east_opt(offset_seconds(captures)?)?
        .from_local_datetime(&time)
        .single()
        .map(|local| local.to_utc())
}

pub fn parse_rfc3339(value: &str) -> Option<DateTime<Utc>> {
    let captures = RFC3339_PATTERN.captures(value)?;
    let month = number(&captures, "month")?;
    instant(&captures, month)
}

fn parse_rfc1123(value: &str) -> Option<DateTime<Utc>> {
    let captures = RFC1123_PATTERN.captures(value)?;
    let name = captures.name("month")?.as_str().to_ascii_lowercase();
    let month = MONTHS.iter().position(|month| *month == name)?;
    instant(&captures, month as u32 + 1)
}

pub fn parse_feed_time(value: &str) -> DateTime<Utc> {
    let value = value.trim();
    parse_rfc1123(value)
        .or_else(|| parse_rfc3339(value))
        .unwrap_or_else(Utc::now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepted_layouts_match_go() {
        let cases = [
            ("Tue, 11 Nov 2026 10:00:00 +0000", "2026-11-11T10:00:00Z"),
            ("Tue, 11 Nov 2026 10:00:00 -0500", "2026-11-11T15:00:00Z"),
            ("Mon, 16 Nov 2026 10:00:00 GMT", "2026-11-16T10:00:00Z"),
            ("Mon, 16 Nov 2026 10:00:00 EST", "2026-11-16T10:00:00Z"),
            ("2026-11-11T10:00:00Z", "2026-11-11T10:00:00Z"),
            ("2026-11-11T10:00:00.5+02:00", "2026-11-11T08:00:00.5Z"),
        ];
        for (input, expected) in cases {
            let expected = DateTime::parse_from_rfc3339(expected).unwrap();
            assert_eq!(parse_feed_time(input), expected, "{input}");
        }
    }

    #[test]
    fn other_formats_fall_back_to_now() {
        for input in [
            "not a date",
            "Tue, 1 Nov 2026 10:00:00 +0000",
            "11 Nov 2026 10:00:00 +0000",
            "2026-11-11 10:00:00Z",
            "",
        ] {
            let before = Utc::now();
            assert!(parse_feed_time(input) >= before, "{input}");
        }
    }
}
