use super::{DEFAULT_REGION, UploadsError, is_https_link};

#[derive(Clone, Default)]
pub struct Config {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub force_path_style: bool,
    pub public_url: String,
}

impl Config {
    pub fn from_env() -> Result<Self, UploadsError> {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> Result<Self, UploadsError> {
        let trimmed = |name: &str| lookup(name).trim().to_string();
        let mut config = Self {
            endpoint: trimmed("S3_ENDPOINT"),
            bucket: trimmed("S3_BUCKET"),
            region: trimmed("S3_REGION"),
            access_key_id: trimmed("S3_ACCESS_KEY_ID"),
            secret_access_key: trimmed("S3_SECRET_ACCESS_KEY"),
            force_path_style: trimmed("S3_FORCE_PATH_STYLE").eq_ignore_ascii_case("true"),
            public_url: String::new(),
        };
        let required = [
            ("S3_ACCESS_KEY_ID", &config.access_key_id),
            ("S3_BUCKET", &config.bucket),
            ("S3_ENDPOINT", &config.endpoint),
            ("S3_SECRET_ACCESS_KEY", &config.secret_access_key),
        ];
        let missing: Vec<&str> = required
            .iter()
            .filter(|(_, value)| value.is_empty())
            .map(|(name, _)| *name)
            .collect();
        if missing.len() == required.len() {
            return Err(UploadsError::NotConfigured);
        }
        if !missing.is_empty() {
            return Err(UploadsError::Invalid(format!(
                "missing {}",
                missing.join(", ")
            )));
        }
        if config.region.is_empty() {
            config.region = DEFAULT_REGION.to_string();
        }
        Ok(config)
    }
}

pub fn picture_link_base(lookup: impl Fn(&str) -> String) -> Result<String, UploadsError> {
    for name in ["SITE_URL", "BASE_URL"] {
        let value = lookup(name);
        let base = value.trim().trim_end_matches('/');
        if base.is_empty() {
            continue;
        }
        if !is_https_link(base) {
            return Err(UploadsError::Invalid(format!(
                "{name} must be an absolute https URL for article pictures"
            )));
        }
        return Ok(base.to_string());
    }
    Err(UploadsError::Invalid(
        "set SITE_URL to the site's https address so article picture links work".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn lookup_from(values: HashMap<&'static str, &'static str>) -> impl Fn(&str) -> String {
        move |name| values.get(name).copied().unwrap_or_default().to_string()
    }

    fn complete_env() -> HashMap<&'static str, &'static str> {
        HashMap::from([
            ("S3_ENDPOINT", "https://account.r2.cloudflarestorage.com"),
            ("S3_BUCKET", "realtalk-uploads"),
            ("S3_ACCESS_KEY_ID", "test-access-key"),
            ("S3_SECRET_ACCESS_KEY", "test-secret-key"),
        ])
    }

    #[test]
    fn no_s3_variables_means_uploads_are_off() {
        let result = Config::from_lookup(lookup_from(HashMap::new()));
        assert!(matches!(result, Err(UploadsError::NotConfigured)));
    }

    #[test]
    fn some_s3_variables_name_the_missing_ones() {
        let mut env = complete_env();
        env.remove("S3_BUCKET");
        env.remove("S3_SECRET_ACCESS_KEY");
        let error = Config::from_lookup(lookup_from(env)).err().unwrap();
        assert_eq!(error.to_string(), "missing S3_BUCKET, S3_SECRET_ACCESS_KEY");
    }

    #[test]
    fn region_defaults_to_auto() {
        let config = Config::from_lookup(lookup_from(complete_env())).unwrap();
        assert_eq!(config.region, DEFAULT_REGION);
    }

    #[test]
    fn picture_links_prefer_the_site_address() {
        let env = HashMap::from([
            ("SITE_URL", "https://www.site.test/"),
            ("BASE_URL", "https://api.site.test"),
        ]);
        assert_eq!(
            picture_link_base(lookup_from(env)).unwrap(),
            "https://www.site.test"
        );
        let env = HashMap::from([("BASE_URL", "https://api.site.test/")]);
        assert_eq!(
            picture_link_base(lookup_from(env)).unwrap(),
            "https://api.site.test"
        );
    }

    #[test]
    fn insecure_or_missing_addresses_are_refused() {
        let env = HashMap::from([
            ("SITE_URL", "http://www.site.test"),
            ("BASE_URL", "https://api.site.test"),
        ]);
        let error = picture_link_base(lookup_from(env)).unwrap_err();
        assert!(error.to_string().contains("SITE_URL"));
        let env = HashMap::from([("BASE_URL", "http://api.test")]);
        let error = picture_link_base(lookup_from(env)).unwrap_err();
        assert!(error.to_string().contains("BASE_URL"));
        let error = picture_link_base(lookup_from(HashMap::new())).unwrap_err();
        assert!(error.to_string().contains("SITE_URL"));
    }
}
