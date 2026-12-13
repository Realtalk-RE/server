use chrono::{DateTime, Utc};
use uuid::Uuid;

pub const ALL_MARKETS: [&str; 5] = ["PHX", "AUS", "DFW", "IND", "LAS"];
pub const ALL_ROLES: [&str; 4] = ["agent", "lender", "contractor", "manager"];
pub const DEFAULT_SEARCH_LIMIT: i64 = 20;
pub const MAX_SEARCH_LIMIT: i64 = 50;
pub const MAX_SQUAD_ROWS: i64 = 200;

const MIN_NAME_CHARS: usize = 2;
const MAX_NAME_CHARS: usize = 80;
const MAX_QUERY_CHARS: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending,
    Accepted,
    Declined,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Declined => "declined",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "accepted" => Some(Self::Accepted),
            "declined" => Some(Self::Declined),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pro {
    pub id: Uuid,
    pub role: String,
    pub name: String,
    pub market: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Person {
    pub id: Uuid,
    pub name: String,
    pub role: String,
    pub market: String,
    pub avatar_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    pub id: Uuid,
    pub status: Status,
    pub created_at: DateTime<Utc>,
    pub responded_at: Option<DateTime<Utc>>,
    pub person: Person,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Squad {
    pub members: Vec<Invite>,
    pub sent: Vec<Invite>,
    pub received: Vec<Invite>,
    pub joined: Vec<Invite>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub person: Person,
    pub invite: Option<(Uuid, Status)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Search {
    pub role: String,
    pub words: String,
    pub limit: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("not found")]
    NotFound,
    #[error("you already invited them")]
    Duplicate,
    #[error("pick a handle first")]
    ProfileMissing,
    #[error("{0:#}")]
    Store(#[from] anyhow::Error),
}

fn validate_role(role: &str) -> Result<String, Error> {
    let role = role.trim().to_lowercase();
    if !ALL_ROLES.contains(&role.as_str()) {
        return Err(Error::Invalid(
            "role must be agent, lender, contractor or manager",
        ));
    }
    Ok(role)
}

fn validate_market(market: &str) -> Result<String, Error> {
    let market = market.trim().to_uppercase();
    if !ALL_MARKETS.contains(&market.as_str()) {
        return Err(Error::Invalid("market must be one RealTalk covers"));
    }
    Ok(market)
}

pub fn validate_pro(pro: Pro) -> Result<Pro, Error> {
    let name = pro.name.split_whitespace().collect::<Vec<_>>().join(" ");
    let length = name.chars().count();
    if !(MIN_NAME_CHARS..=MAX_NAME_CHARS).contains(&length) {
        return Err(Error::Invalid("name must be 2 to 80 characters"));
    }
    Ok(Pro {
        role: validate_role(&pro.role)?,
        market: validate_market(&pro.market)?,
        name,
        ..pro
    })
}

pub fn validate_search(search: Search) -> Result<Search, Error> {
    let role = if search.role.trim().is_empty() {
        String::new()
    } else {
        validate_role(&search.role)?
    };
    let words = search
        .words
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if words.chars().count() > MAX_QUERY_CHARS {
        return Err(Error::Invalid("search is too long"));
    }
    let limit = match search.limit {
        limit if limit <= 0 => DEFAULT_SEARCH_LIMIT,
        limit => limit.min(MAX_SEARCH_LIMIT),
    };
    Ok(Search { role, words, limit })
}

pub fn like_pattern(words: &str) -> String {
    let escaped: String = words
        .chars()
        .flat_map(|letter| match letter {
            '\\' | '%' | '_' => vec!['\\', letter],
            other => vec![other],
        })
        .collect();
    format!("%{escaped}%")
}
