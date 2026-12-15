use super::{PortfolioError, Property};

pub const MAX_TOWN_HOMES: i64 = 200;
const AREA_DECIMALS: f64 = 100.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TownVisibility {
    Area,
    Exact,
}

impl TownVisibility {
    pub fn parse(value: &str) -> Result<Self, PortfolioError> {
        match value {
            "area" => Ok(Self::Area),
            "exact" => Ok(Self::Exact),
            _ => Err(PortfolioError::Invalid(
                "visibility must be area or exact".to_string(),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Area => "area",
            Self::Exact => "exact",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Location {
    pub latitude: f64,
    pub longitude: f64,
}

impl Location {
    pub fn new(latitude: f64, longitude: f64) -> Result<Self, PortfolioError> {
        let valid = latitude.is_finite()
            && longitude.is_finite()
            && (-90.0..=90.0).contains(&latitude)
            && (-180.0..=180.0).contains(&longitude);
        if valid {
            Ok(Self {
                latitude,
                longitude,
            })
        } else {
            Err(PortfolioError::Invalid(
                "latitude must be -90 to 90 and longitude -180 to 180".to_string(),
            ))
        }
    }

    pub fn blurred(self) -> Self {
        let round = |degrees: f64| (degrees * AREA_DECIMALS).round() / AREA_DECIMALS;
        Self {
            latitude: round(self.latitude),
            longitude: round(self.longitude),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TownHome {
    pub id: uuid::Uuid,
    pub name: String,
    pub market: String,
    pub property_type: String,
    pub units: i64,
    pub location: Option<Location>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PublicTown {
    pub handle: String,
    pub visibility: TownVisibility,
    pub homes: Vec<TownHome>,
}

impl PublicTown {
    pub fn disclosed(mut self) -> Self {
        if self.visibility == TownVisibility::Area {
            for home in &mut self.homes {
                home.name = String::new();
                home.location = home.location.map(Location::blurred);
            }
        }
        self
    }
}

impl Property {
    pub fn location(&self) -> Option<Location> {
        Some(Location {
            latitude: self.latitude?,
            longitude: self.longitude?,
        })
    }
}
