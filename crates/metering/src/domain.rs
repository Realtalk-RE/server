use chrono::{DateTime, Datelike, NaiveDate, Utc};

pub(crate) const MAX_ITEM_BYTES: usize = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Article,
    Calculator,
}

impl Kind {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "article" => Some(Self::Article),
            "calculator" => Some(Self::Calculator),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Article => "article",
            Self::Calculator => "calculator",
        }
    }

    pub fn monthly_limit(self) -> i64 {
        match self {
            Self::Article => 5,
            Self::Calculator => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeterResult {
    pub allowed: bool,
    pub member: bool,
    pub used: i64,
    pub limit: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum MeterError {
    #[error("invalid meter use")]
    InvalidUse,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub(crate) fn period(moment: DateTime<Utc>) -> NaiveDate {
    let date = moment.date_naive();
    date.with_day(1).unwrap_or(date)
}
