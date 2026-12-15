use std::collections::HashSet;

use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use super::HistoryPoint;

pub const PROPERTY_TYPES: [&str; 7] = [
    "single-family",
    "multifamily",
    "duplex",
    "short-term",
    "fixer",
    "land",
    "commercial",
];
pub const MARKET_CODES: [&str; 5] = ["PHX", "AUS", "DFW", "IND", "LAS"];
pub const MAX_NAME_CHARS: usize = 80;
pub const MAX_ADDRESS_CHARS: usize = 200;
pub const MAX_CITY_CHARS: usize = 80;
pub const MAX_UNITS: i64 = 1000;
pub const MAX_DOLLARS: i64 = 1_000_000_000;
pub const MAX_MONTHLY: i64 = 10_000_000;

#[derive(Debug, thiserror::Error)]
pub enum PortfolioError {
    #[error("invalid property: {0}")]
    Invalid(String),
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Store(#[from] anyhow::Error),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Input {
    pub name: String,
    pub address: String,
    pub city: String,
    pub market: String,
    pub property_type: String,
    pub units: i64,
    pub purchase_price: i64,
    pub current_value: i64,
    pub loan_balance: i64,
    pub monthly_rent: i64,
    pub monthly_mortgage: i64,
    pub monthly_expenses: i64,
    pub purchased_on: Option<NaiveDate>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Property {
    pub id: Uuid,
    pub input: Input,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub value_as_of: Option<NaiveDate>,
    pub is_public: bool,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub estimated_value: i64,
    pub value_source: &'static str,
    pub history: Vec<HistoryPoint>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PublicDoor {
    pub handle: String,
    pub property: Property,
}

pub const DEFAULT_PUBLIC_DOORS: i64 = 20;
pub const MAX_PUBLIC_DOORS: i64 = 50;

pub fn public_door_limit(requested: Option<i64>) -> i64 {
    requested
        .unwrap_or(DEFAULT_PUBLIC_DOORS)
        .clamp(1, MAX_PUBLIC_DOORS)
}

impl Property {
    pub fn monthly_cash_flow(&self) -> i64 {
        self.input.monthly_rent - self.input.monthly_mortgage - self.input.monthly_expenses
    }

    pub fn value(&self) -> i64 {
        [self.estimated_value, self.input.current_value]
            .into_iter()
            .find(|value| *value > 0)
            .unwrap_or(self.input.purchase_price)
    }

    pub fn equity(&self) -> i64 {
        self.value() - self.input.loan_balance
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub properties: usize,
    pub doors: i64,
    pub markets: usize,
    pub monthly_rent: i64,
    pub monthly_cash_flow: i64,
    pub value: i64,
    pub equity: i64,
}

pub fn summarize(properties: &[Property]) -> Summary {
    let mut summary = Summary {
        properties: properties.len(),
        ..Summary::default()
    };
    let mut markets = HashSet::new();
    for property in properties {
        summary.doors += property.input.units;
        summary.monthly_rent += property.input.monthly_rent;
        summary.monthly_cash_flow += property.monthly_cash_flow();
        summary.value += property.value();
        summary.equity += property.equity();
        if !property.input.market.is_empty() {
            markets.insert(property.input.market.as_str());
        }
    }
    summary.markets = markets.len();
    summary
}

fn invalid(message: String) -> PortfolioError {
    PortfolioError::Invalid(message)
}

fn check_range(fields: [(&str, i64); 3], max: i64) -> Result<(), PortfolioError> {
    match fields
        .into_iter()
        .find(|(_, dollars)| !(0..=max).contains(dollars))
    {
        Some((name, _)) => Err(invalid(format!("{name} must be 0 to {max}"))),
        None => Ok(()),
    }
}

impl Input {
    pub fn normalized(mut self) -> Result<Self, PortfolioError> {
        self.name = self.name.trim().to_string();
        self.address = self.address.trim().to_string();
        self.city = self.city.trim().to_string();
        self.market = self.market.trim().to_uppercase();
        self.property_type = self.property_type.trim().to_string();
        if self.units == 0 {
            self.units = 1;
        }
        if self.name.is_empty() || self.name.chars().count() > MAX_NAME_CHARS {
            return Err(invalid(format!(
                "name must be 1 to {MAX_NAME_CHARS} characters"
            )));
        }
        if self.address.chars().count() > MAX_ADDRESS_CHARS {
            return Err(invalid(format!(
                "address must be at most {MAX_ADDRESS_CHARS} characters"
            )));
        }
        if self.city.is_empty() || self.city.chars().count() > MAX_CITY_CHARS {
            return Err(invalid(format!(
                "city must be 1 to {MAX_CITY_CHARS} characters"
            )));
        }
        if !self.market.is_empty() && !MARKET_CODES.contains(&self.market.as_str()) {
            return Err(invalid(format!(
                "market must be one of {}, or empty",
                MARKET_CODES.join(", ")
            )));
        }
        if !PROPERTY_TYPES.contains(&self.property_type.as_str()) {
            return Err(invalid(format!(
                "type must be one of {}",
                PROPERTY_TYPES.join(", ")
            )));
        }
        if !(1..=MAX_UNITS).contains(&self.units) {
            return Err(invalid(format!("units must be 1 to {MAX_UNITS}")));
        }
        check_range(
            [
                ("purchase price", self.purchase_price),
                ("current value", self.current_value),
                ("loan balance", self.loan_balance),
            ],
            MAX_DOLLARS,
        )?;
        check_range(
            [
                ("monthly rent", self.monthly_rent),
                ("monthly mortgage", self.monthly_mortgage),
                ("monthly expenses", self.monthly_expenses),
            ],
            MAX_MONTHLY,
        )?;
        Ok(self)
    }
}
