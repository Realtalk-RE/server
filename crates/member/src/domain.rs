pub const ROLES: [&str; 6] = [
    "new",
    "investor",
    "agent",
    "lender",
    "contractor",
    "manager",
];
pub const STRATEGIES: [&str; 7] = [
    "long-term",
    "house-hack",
    "brrrr",
    "short-term",
    "mid-term",
    "flip",
    "section-8",
];
pub const MAX_MARKETS: usize = 5;

const MIN_MARKET_CHARS: usize = 2;
const MAX_MARKET_CHARS: usize = 80;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answers {
    pub role: String,
    pub strategies: Vec<String>,
    pub market_ids: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0:#}")]
    Store(#[from] anyhow::Error),
}

fn keep_first<T: PartialEq>(items: Vec<T>) -> Vec<T> {
    let mut kept: Vec<T> = Vec::with_capacity(items.len());
    for item in items {
        if !kept.contains(&item) {
            kept.push(item);
        }
    }
    kept
}

fn valid_market(id: &str) -> bool {
    let length = id.len();
    (MIN_MARKET_CHARS..=MAX_MARKET_CHARS).contains(&length)
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub fn validate(answers: Answers) -> Result<Answers, Error> {
    let role = answers.role.trim().to_string();
    if !role.is_empty() && !ROLES.contains(&role.as_str()) {
        return Err(Error::Invalid("role is not one RealTalk offers"));
    }
    let strategies = keep_first(
        answers
            .strategies
            .into_iter()
            .map(|strategy| strategy.trim().to_string())
            .collect(),
    );
    if strategies
        .iter()
        .any(|strategy| !STRATEGIES.contains(&strategy.as_str()))
    {
        return Err(Error::Invalid("strategy is not one RealTalk offers"));
    }
    let market_ids = keep_first(
        answers
            .market_ids
            .into_iter()
            .map(|id| id.trim().to_string())
            .collect(),
    );
    if market_ids.len() > MAX_MARKETS {
        return Err(Error::Invalid("pick up to five cities"));
    }
    if market_ids.iter().any(|id| !valid_market(id)) {
        return Err(Error::Invalid("city is not valid"));
    }
    Ok(Answers {
        role,
        strategies,
        market_ids,
    })
}
