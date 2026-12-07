use std::net::Ipv6Addr;

use chrono::{DateTime, Utc};
use uuid::Uuid;

pub const MARKETS: [&str; 5] = ["PHX", "AUS", "DFW", "IND", "LAS"];
pub const DEFAULT_DAYS: i64 = 3;
pub const MAX_DAYS: i64 = 14;
pub const MAX_REASONS: i64 = 10;
pub const DEFAULT_LIMIT: i64 = 20;
pub const MAX_LIMIT: i64 = 50;

const MAX_PRICE: i64 = 100_000_000;
const MAX_TEXT_CHARS: usize = 280;
const NANOS_PER_DAY: i64 = 86_400_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Buy,
    Pass,
    Counter,
}

impl Answer {
    pub fn as_str(self) -> &'static str {
        match self {
            Answer::Buy => "buy",
            Answer::Pass => "pass",
            Answer::Counter => "counter",
        }
    }

    pub fn from_stored(value: &str) -> Option<Self> {
        match value {
            "buy" => Some(Answer::Buy),
            "pass" => Some(Answer::Pass),
            "counter" => Some(Answer::Counter),
            _ => None,
        }
    }

    pub fn parse_input(value: &str) -> Result<Self, Error> {
        Self::from_stored(&value.trim().to_lowercase())
            .ok_or(Error::Invalid("answer must be buy, pass or counter"))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Property {
    pub listing_id: String,
    pub image: String,
    pub image_alt: String,
    pub price: i64,
    pub original_price: i64,
    pub specs: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub buy: i64,
    pub pass: i64,
    pub counter: i64,
}

impl Counts {
    pub fn without(mut self, answer: Option<Answer>) -> Self {
        match answer {
            Some(Answer::Buy) => self.buy = (self.buy - 1).max(0),
            Some(Answer::Pass) => self.pass = (self.pass - 1).max(0),
            Some(Answer::Counter) => self.counter = (self.counter - 1).max(0),
            None => {}
        }
        self
    }
}

#[derive(Debug, Clone)]
pub struct Reason {
    pub account_id: Uuid,
    pub handle: String,
    pub avatar_url: String,
    pub answer: Option<Answer>,
    pub text: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct Poll {
    pub id: Uuid,
    pub author_handle: String,
    pub author_avatar: String,
    pub market: String,
    pub prompt: String,
    pub property: Property,
    pub created_at: DateTime<Utc>,
    pub closes_at: DateTime<Utc>,
    pub counts: Counts,
    pub mine: Option<Answer>,
    pub my_reason: String,
    pub reasons: Vec<Reason>,
}

impl Poll {
    pub fn closed(&self, now: DateTime<Utc>) -> bool {
        now >= self.closes_at
    }

    pub fn days_left(&self, now: DateTime<Utc>) -> i64 {
        if self.closed(now) {
            return 0;
        }
        let left = (self.closes_at - now).num_nanoseconds().unwrap_or(i64::MAX);
        left.saturating_add(NANOS_PER_DAY - 1) / NANOS_PER_DAY
    }
}

#[derive(Debug, Clone, Default)]
pub struct NewPoll {
    pub market: String,
    pub prompt: String,
    pub property: Property,
    pub days: i64,
}

#[derive(Debug, Clone)]
pub struct PollRecord {
    pub id: Uuid,
    pub author_id: Uuid,
    pub market: String,
    pub prompt: String,
    pub property: Property,
    pub created: DateTime<Utc>,
    pub closes: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("poll not found")]
    NotFound,
    #[error("this poll has closed")]
    Closed,
    #[error("vote before saying why")]
    NoVote,
    #[error("pick a handle first")]
    ProfileMissing,
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0:#}")]
    Store(#[from] anyhow::Error),
}

pub fn market_filter(market: &str) -> Result<String, Error> {
    let market = market.trim().to_uppercase();
    if !market.is_empty() && !MARKETS.contains(&market.as_str()) {
        return Err(Error::Invalid(
            "market must be one of the markets RealTalk covers",
        ));
    }
    Ok(market)
}

pub fn page_limit(limit: i64) -> i64 {
    match limit {
        ..=0 => DEFAULT_LIMIT,
        _ => limit.min(MAX_LIMIT),
    }
}

pub fn clean_reason(text: &str) -> Result<String, Error> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(Error::Invalid("a reason is at most 280 characters"));
    }
    Ok(text)
}

pub fn validate_new_poll(input: NewPoll) -> Result<NewPoll, Error> {
    let market = input.market.trim().to_uppercase();
    let prompt = input.prompt.trim().to_string();
    let property = Property {
        listing_id: input.property.listing_id.trim().to_string(),
        image: input.property.image.trim().to_string(),
        image_alt: input.property.image_alt.trim().to_string(),
        specs: input.property.specs.trim().to_string(),
        ..input.property
    };
    let days = match input.days {
        0 => DEFAULT_DAYS,
        days => days,
    };
    let problem = if !MARKETS.contains(&market.as_str()) {
        Some("market must be one of the markets RealTalk covers")
    } else if prompt.is_empty() || prompt.chars().count() > MAX_TEXT_CHARS {
        Some("the question must be 1-280 characters")
    } else if property.price <= 0 || property.price > MAX_PRICE {
        Some("the home needs a price")
    } else if property.original_price != 0
        && (property.original_price <= property.price || property.original_price > MAX_PRICE)
    {
        Some("the original price must be higher than the price, or 0")
    } else if property.specs.chars().count() > 120 {
        Some("specs are at most 120 characters")
    } else if property.image_alt.chars().count() > 200 {
        Some("image description is at most 200 characters")
    } else if property.listing_id.len() > 200 {
        Some("listing id is too long")
    } else if !property.image.is_empty() && !valid_image_url(&property.image) {
        Some("the image must be a site path or an https link")
    } else if !(1..=MAX_DAYS).contains(&days) {
        Some("a poll stays open 1-14 days")
    } else {
        None
    };
    match problem {
        Some(message) => Err(Error::Invalid(message)),
        None => Ok(NewPoll {
            market,
            prompt,
            property,
            days,
        }),
    }
}

pub fn valid_image_url(raw: &str) -> bool {
    if raw.len() > 2048 {
        return false;
    }
    if raw.starts_with('/') && !raw.starts_with("//") {
        return true;
    }
    is_https_url_with_host(raw)
}

fn is_https_url_with_host(raw: &str) -> bool {
    let (url, fragment) = raw.split_once('#').unwrap_or((raw, ""));
    if url.bytes().any(|byte| byte < b' ' || byte == 0x7f) || !valid_escapes(fragment) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let hierarchy = rest.split_once('?').map_or(rest, |(before, _)| before);
    let Some(after_slashes) = hierarchy.strip_prefix("//") else {
        return false;
    };
    let path_start = after_slashes.find('/').unwrap_or(after_slashes.len());
    let (authority, path) = after_slashes.split_at(path_start);
    let host = match authority.rsplit_once('@') {
        Some((userinfo, host)) if valid_userinfo(userinfo) => host,
        Some(_) => return false,
        None => authority,
    };
    !host.is_empty() && valid_host(host) && valid_escapes(path)
}

fn valid_escapes(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.iter().enumerate().all(|(index, &byte)| {
        byte != b'%'
            || bytes
                .get(index + 1..index + 3)
                .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
    })
}

fn valid_userinfo(userinfo: &str) -> bool {
    userinfo
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-._:~!$&'()*+,;=%@".contains(&byte))
        && valid_escapes(userinfo)
}

fn valid_host(host: &str) -> bool {
    if let Some(bracketed) = host.strip_prefix('[') {
        let Some((address, port)) = bracketed.rsplit_once(']') else {
            return false;
        };
        let (address, zone) = match address.split_once("%25") {
            Some((address, zone)) => (address, Some(zone)),
            None => (address, None),
        };
        return !bracketed.contains('[')
            && valid_optional_port(port)
            && zone.is_none_or(|zone| !zone.is_empty() && valid_escapes(zone))
            && address.parse::<Ipv6Addr>().is_ok();
    }
    if host.contains('[') {
        return false;
    }
    if let Some(colon) = host.find(':')
        && !valid_optional_port(&host[colon..])
    {
        return false;
    }
    valid_host_characters(host)
}

fn valid_optional_port(port: &str) -> bool {
    port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
}

fn valid_host_characters(host: &str) -> bool {
    let plain = host.bytes().all(|byte| {
        !byte.is_ascii()
            || byte.is_ascii_alphanumeric()
            || b"-_.~!$&'()*+,;=:[]<>\"%".contains(&byte)
    });
    let escapes_allowed = host.match_indices('%').all(|(index, _)| {
        host.get(index..index + 3).is_some_and(|escape| {
            escape == "%25"
                || matches!(escape.as_bytes()[1], b'8'..=b'9' | b'a'..=b'f' | b'A'..=b'F')
        })
    });
    plain && valid_escapes(host) && escapes_allowed
}
