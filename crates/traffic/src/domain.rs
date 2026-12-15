use uuid::Uuid;

pub const WINDOW_DAYS: i64 = 30;

const MAX_PATH_CHARS: usize = 120;
const MAX_SEGMENTS: usize = 3;
const NEWS_SEGMENTS: usize = 2;
const MIN_KEY_CHARS: usize = 8;
const MAX_KEY_CHARS: usize = 64;

const SITE_SECTIONS: [&str; 30] = [
    "analyze",
    "ask",
    "behind-the-shine",
    "beta",
    "companies",
    "compare",
    "deals",
    "guides",
    "learn",
    "managers",
    "map",
    "markets",
    "membership",
    "mentorship",
    "news",
    "podcasts",
    "polls",
    "prices",
    "privacy",
    "promise",
    "properties",
    "rates",
    "rentals",
    "search",
    "start",
    "terms",
    "topics",
    "trust",
    "videos",
    "welcome",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageStats {
    pub path: String,
    pub views: i64,
    pub visitors: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("not an editor")]
    Forbidden,
    #[error("{0:#}")]
    Store(#[from] anyhow::Error),
}

pub fn site_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_PATH_CHARS {
        return None;
    }
    let route = trimmed.split(['?', '#']).next().unwrap_or_default();
    let segments: Vec<String> = route
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(str::to_lowercase)
        .collect();
    if segments.len() > MAX_SEGMENTS {
        return None;
    }
    let well_formed = segments.iter().all(|segment| {
        segment
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    });
    if !well_formed {
        return None;
    }
    let Some(section) = segments.first() else {
        return Some("/".to_string());
    };
    if !SITE_SECTIONS.contains(&section.as_str()) {
        return None;
    }
    let kept = if section == "news" {
        &segments[..segments.len().min(NEWS_SEGMENTS)]
    } else {
        &segments[..]
    };
    Some(format!("/{}", kept.join("/")))
}

pub fn visitor_id(account: Option<Uuid>, client_key: &str) -> Result<String, Error> {
    if let Some(account) = account {
        return Ok(format!("u:{account}"));
    }
    let key = client_key.trim();
    let length = key.chars().count();
    let well_formed = key
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !(MIN_KEY_CHARS..=MAX_KEY_CHARS).contains(&length) || !well_formed {
        return Err(Error::Invalid("visitor key is not valid"));
    }
    Ok(format!("a:{key}"))
}
