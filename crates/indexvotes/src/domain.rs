use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    National,
    Phoenix,
    Austin,
    Dallas,
    Indy,
    Vegas,
}

pub const ALL_SCOPES: [Scope; 6] = [
    Scope::National,
    Scope::Phoenix,
    Scope::Austin,
    Scope::Dallas,
    Scope::Indy,
    Scope::Vegas,
];

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::National => "US",
            Scope::Phoenix => "PHX",
            Scope::Austin => "AUS",
            Scope::Dallas => "DFW",
            Scope::Indy => "IND",
            Scope::Vegas => "LAS",
        }
    }

    pub fn from_stored(value: &str) -> Option<Self> {
        ALL_SCOPES.into_iter().find(|scope| scope.as_str() == value)
    }

    pub fn parse_input(value: &str) -> Result<Self, Error> {
        Self::from_stored(&value.trim().to_uppercase()).ok_or(Error::Invalid(
            "scope must be US or a market RealTalk covers",
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Buy,
    Rent,
}

impl Answer {
    pub fn as_str(self) -> &'static str {
        match self {
            Answer::Buy => "buy",
            Answer::Rent => "rent",
        }
    }

    pub fn from_stored(value: &str) -> Option<Self> {
        match value {
            "buy" => Some(Answer::Buy),
            "rent" => Some(Answer::Rent),
            _ => None,
        }
    }

    pub fn parse_input(value: &str) -> Result<Self, Error> {
        Self::from_stored(&value.trim().to_lowercase())
            .ok_or(Error::Invalid("answer must be buy or rent"))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub buy: i64,
    pub rent: i64,
    pub mine: Option<Answer>,
}

pub type Tallies = BTreeMap<Scope, Tally>;

pub fn with_national_total(stored: &Tallies) -> Tallies {
    let mut national = Tally {
        mine: stored.get(&Scope::National).and_then(|tally| tally.mine),
        ..Tally::default()
    };
    let mut tallies = Tallies::new();
    for scope in ALL_SCOPES {
        let tally = stored.get(&scope).copied().unwrap_or_default();
        tallies.insert(scope, tally);
        national.buy += tally.buy;
        national.rent += tally.rent;
    }
    tallies.insert(Scope::National, national);
    tallies
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0:#}")]
    Store(#[from] anyhow::Error),
}
