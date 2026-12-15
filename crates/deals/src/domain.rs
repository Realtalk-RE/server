use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_DEALS: usize = 200;
pub const MAX_SUBS: usize = 100;
pub const MAX_LINKS: usize = 50;
pub const MAX_CHECKS: usize = 50;
pub const MAX_NOTES: usize = 10_000;
pub const MAX_JSON_BYTES: usize = 8 << 10;
pub const MAX_REFERENCE: usize = 64;
pub const LIST_LIMIT: i64 = MAX_DEALS as i64;

const MAX_KEY: usize = 200;
const MAX_TITLE: usize = 300;
const MAX_VALUE: usize = 100;
const MAX_SUB_TITLE: usize = 200;
const MAX_LABEL: usize = 200;
const MAX_HREF: usize = 2000;
const KINDS: [&str; 2] = ["property", "result"];
const STAGES: [&str; 5] = ["watch", "analyze", "offer", "escrow", "vault"];
const SUB_STAGES: [&str; 2] = ["offer", "escrow"];
const LINK_SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

#[derive(Debug, thiserror::Error)]
pub enum DealError {
    #[error("invalid deal: {0}")]
    Invalid(String),
    #[error("too many deals")]
    TooMany,
    #[error(transparent)]
    Store(#[from] anyhow::Error),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sub {
    #[serde(rename = "ref")]
    pub reference: String,
    pub stage: String,
    pub title: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default)]
    pub label: String,
    pub href: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DealInput {
    pub kind: String,
    pub stage: String,
    pub title: String,
    #[serde(default)]
    pub sub: String,
    #[serde(default)]
    pub value: String,
    #[serde(default = "empty_object")]
    pub numbers: Value,
    #[serde(default = "empty_object")]
    pub snapshot: Value,
    #[serde(default)]
    pub checks: BTreeMap<String, bool>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub subs: Vec<Sub>,
    #[serde(default)]
    pub links: Vec<Link>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Deal {
    pub key: String,
    #[serde(flatten)]
    pub input: DealInput,
    pub created_at: DateTime<Utc>,
}

fn empty_object() -> Value {
    Value::Object(Default::default())
}

fn invalid<T>(message: &str) -> Result<T, DealError> {
    Err(DealError::Invalid(message.to_string()))
}

fn within(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&text.chars().count())
}

fn small_object(value: &Value) -> bool {
    value.is_object()
        && serde_json::to_vec(value)
            .map(|bytes| bytes.len() <= MAX_JSON_BYTES)
            .unwrap_or(false)
}

fn distinct(references: impl Iterator<Item = String>) -> bool {
    let mut seen = HashSet::new();
    references
        .into_iter()
        .all(|reference| seen.insert(reference))
}

pub fn validate_key(key: &str) -> Result<(), DealError> {
    if within(key, 1, MAX_KEY) && key.trim() == key {
        Ok(())
    } else {
        invalid("key must be 1 to 200 characters with no outer spaces")
    }
}

impl DealInput {
    pub fn validate(&self) -> Result<(), DealError> {
        if !KINDS.contains(&self.kind.as_str()) {
            return invalid("kind must be property or result");
        }
        if !STAGES.contains(&self.stage.as_str()) {
            return invalid("stage is not a pipeline stage");
        }
        if !within(&self.title, 1, MAX_TITLE) {
            return invalid("title must be 1 to 300 characters");
        }
        if !within(&self.sub, 0, MAX_TITLE) || !within(&self.value, 0, MAX_VALUE) {
            return invalid("sub or value is too long");
        }
        if !small_object(&self.numbers) || !small_object(&self.snapshot) {
            return invalid("numbers and snapshot must be small objects");
        }
        if !within(&self.notes, 0, MAX_NOTES) {
            return invalid("notes must be at most 10,000 characters");
        }
        if self.checks.len() > MAX_CHECKS
            || self
                .checks
                .keys()
                .any(|name| !within(name, 1, MAX_REFERENCE))
        {
            return invalid("too many checks, or a check name is too long");
        }
        self.validate_subs()?;
        self.validate_links()
    }

    fn validate_subs(&self) -> Result<(), DealError> {
        if self.subs.len() > MAX_SUBS {
            return invalid("too many sub-issues");
        }
        let fine = self.subs.iter().all(|sub| {
            within(&sub.reference, 1, MAX_REFERENCE)
                && SUB_STAGES.contains(&sub.stage.as_str())
                && within(&sub.title, 1, MAX_SUB_TITLE)
        });
        if !fine {
            return invalid("a sub-issue has a bad reference, stage or title");
        }
        if !distinct(self.subs.iter().map(|sub| sub.reference.clone())) {
            return invalid("sub-issue references must be unique");
        }
        Ok(())
    }

    fn validate_links(&self) -> Result<(), DealError> {
        if self.links.len() > MAX_LINKS {
            return invalid("too many resources");
        }
        let fine = self.links.iter().all(|link| {
            within(&link.reference, 1, MAX_REFERENCE)
                && within(&link.label, 0, MAX_LABEL)
                && within(&link.href, 1, MAX_HREF)
                && LINK_SCHEMES
                    .iter()
                    .any(|scheme| link.href.to_ascii_lowercase().starts_with(scheme))
        });
        if !fine {
            return invalid("a resource needs an http, https or mailto address");
        }
        if !distinct(self.links.iter().map(|link| link.reference.clone())) {
            return invalid("resource references must be unique");
        }
        Ok(())
    }
}
