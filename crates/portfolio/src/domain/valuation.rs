use chrono::{DateTime, Datelike, Months, NaiveDate, NaiveTime, Utc};
use rt_market::{Point, add_months};

use super::Property;

pub const SOURCE_MEMBER: &str = "member";
pub const SOURCE_ZILLOW_VALUES: &str = "zillow-zhvi";
const DEFAULT_HISTORY: i32 = 12;
const MAX_HISTORY_MONTHS: i32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryPoint {
    pub date: NaiveDate,
    pub value: i64,
}

fn midnight(date: NaiveDate) -> DateTime<Utc> {
    date.and_time(NaiveTime::MIN).and_utc()
}

fn month_start(at: DateTime<Utc>) -> DateTime<Utc> {
    let date = at.date_naive();
    midnight(date.with_day(1).unwrap_or(date))
}

fn index_at(points: &[Point], at: DateTime<Utc>) -> f64 {
    let Some(first) = points.first() else {
        return 0.0;
    };
    let month = month_start(at);
    points
        .iter()
        .take_while(|point| point.month <= month)
        .last()
        .map_or(first.value, |point| point.value)
}

pub fn estimate(
    points: &[Point],
    anchor_value: i64,
    anchor_at: DateTime<Utc>,
    at: DateTime<Utc>,
) -> Option<i64> {
    let from = index_at(points, anchor_at);
    let to = index_at(points, at);
    if anchor_value <= 0 || from <= 0.0 || to <= 0.0 {
        return None;
    }
    Some((anchor_value as f64 * to / from + 0.5) as i64)
}

pub fn history(
    points: &[Point],
    anchor_value: i64,
    anchor_at: DateTime<Utc>,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Vec<HistoryPoint> {
    let end = month_start(to);
    let months = std::iter::successors(Some(month_start(from)), |month| {
        month.checked_add_months(Months::new(1))
    })
    .take_while(|month| *month < end);
    months
        .chain([to])
        .map(|at| {
            Some(HistoryPoint {
                date: at.date_naive(),
                value: estimate(points, anchor_value, anchor_at, at)?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

impl Property {
    fn anchor(&self) -> Option<(i64, DateTime<Utc>)> {
        if self.input.current_value > 0 {
            let at = self.value_as_of.map_or(self.updated_at, midnight);
            return Some((self.input.current_value, at));
        }
        self.input
            .purchased_on
            .filter(|_| self.input.purchase_price > 0)
            .map(|date| (self.input.purchase_price, midnight(date)))
    }

    fn history_start(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        match self.input.purchased_on {
            None => add_months(now, -DEFAULT_HISTORY),
            Some(date) => midnight(date).max(add_months(now, -MAX_HISTORY_MONTHS)),
        }
    }

    pub fn valued(mut self, points: &[Point], now: DateTime<Utc>) -> Self {
        self.value_source = SOURCE_MEMBER;
        let Some((anchor_value, anchor_at)) = self.anchor() else {
            return self;
        };
        let Some(current) = estimate(points, anchor_value, anchor_at, now) else {
            return self;
        };
        self.estimated_value = current;
        self.value_source = SOURCE_ZILLOW_VALUES;
        self.history = history(
            points,
            anchor_value,
            anchor_at,
            self.history_start(now),
            now,
        );
        self
    }
}
