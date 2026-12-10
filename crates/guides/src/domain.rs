use std::time::Duration;

pub const LINK_LIFETIME: Duration = Duration::from_secs(300);
const DEFAULT_REGION: &str = "auto";

const GUIDE_FILES: &[(&str, &str)] = &[
    ("house-hacking", "house-hackers-ultimate-guide.pdf"),
    ("brrrr", "brrrr-investors-ultimate-guide.pdf"),
    ("deal-checklist", "deal-analysis-checklist.pdf"),
    ("loan-playbook", "investors-loan-playbook.pdf"),
    (
        "long-distance",
        "long-distance-investors-ultimate-guide.pdf",
    ),
    (
        "better-than-cash-flow",
        "better-than-cash-flow-ultimate-guide.pdf",
    ),
    ("pillars", "pillars-of-wealth-ultimate-guide.pdf"),
    ("buyers", "blueprint-for-buyers.pdf"),
    ("sellers", "blueprint-for-sellers.pdf"),
    ("sold", "sold-ultimate-guide.pdf"),
    ("skill", "skill-ultimate-guide.pdf"),
    ("scale", "scale-ultimate-guide.pdf"),
];

pub fn guide_file(id: &str) -> Option<&'static str> {
    GUIDE_FILES
        .iter()
        .find(|(guide, _)| *guide == id)
        .map(|(_, file)| *file)
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unknown guide")]
    UnknownGuide,
    #[error("guide downloads are not configured")]
    NotConfigured,
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

#[derive(Clone, Default)]
pub struct Config {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl Config {
    pub fn from_env() -> Result<Self, Error> {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> Result<Self, Error> {
        let trimmed = |name: &str| lookup(name).trim().to_string();
        let mut config = Self {
            endpoint: trimmed("GUIDES_S3_ENDPOINT"),
            bucket: trimmed("GUIDES_S3_BUCKET"),
            region: trimmed("GUIDES_S3_REGION"),
            access_key_id: trimmed("GUIDES_S3_ACCESS_KEY_ID"),
            secret_access_key: trimmed("GUIDES_S3_SECRET_ACCESS_KEY"),
        };
        let required = [
            ("GUIDES_S3_ACCESS_KEY_ID", &config.access_key_id),
            ("GUIDES_S3_BUCKET", &config.bucket),
            ("GUIDES_S3_ENDPOINT", &config.endpoint),
            ("GUIDES_S3_SECRET_ACCESS_KEY", &config.secret_access_key),
        ];
        let missing: Vec<&str> = required
            .iter()
            .filter(|(_, value)| value.is_empty())
            .map(|(name, _)| *name)
            .collect();
        if missing.len() == required.len() {
            return Err(Error::NotConfigured);
        }
        if !missing.is_empty() {
            return Err(Error::Invalid(format!("missing {}", missing.join(", "))));
        }
        if config.region.is_empty() {
            config.region = DEFAULT_REGION.to_string();
        }
        Ok(config)
    }
}
