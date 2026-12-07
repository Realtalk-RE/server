use rt_articles::GoUrl;

const PROTECTED_RESOURCE_PATH: &str = "/.well-known/oauth-protected-resource";
const MCP_PATH: &str = "/mcp";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("MCP_AUTHORIZATION_SERVER is not set")]
    NotConfigured,
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    pub resource_url: String,
    pub authorization_server: String,
    pub site_url: String,
}

fn absolute(value: &str) -> Option<GoUrl> {
    GoUrl::parse(value).filter(|url| !url.scheme.is_empty() && !url.host.is_empty())
}

pub fn resource_metadata_url(resource_url: &str) -> String {
    match GoUrl::parse(resource_url) {
        Some(parsed) if !parsed.host.is_empty() => format!(
            "{}://{}{PROTECTED_RESOURCE_PATH}{}",
            parsed.scheme,
            parsed.host_string(),
            parsed.path_string().trim_end_matches('/')
        ),
        _ => String::new(),
    }
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> Result<Self, ConfigError> {
        let trimmed = |name: &str| lookup(name).trim().to_string();
        let base = |name: &str| trimmed(name).trim_end_matches('/').to_string();
        let authorization_server = base("MCP_AUTHORIZATION_SERVER");
        if authorization_server.is_empty() {
            return Err(ConfigError::NotConfigured);
        }
        let mut resource_url = trimmed("MCP_RESOURCE_URL");
        if resource_url.is_empty() {
            let base_url = base("BASE_URL");
            if base_url.is_empty() {
                return Err(ConfigError::Invalid(
                    "set MCP_RESOURCE_URL or BASE_URL so the MCP endpoint knows its public address"
                        .to_string(),
                ));
            }
            resource_url = format!("{base_url}{MCP_PATH}");
        }
        for (name, value) in [
            ("MCP_AUTHORIZATION_SERVER", &authorization_server),
            ("MCP_RESOURCE_URL", &resource_url),
        ] {
            if absolute(value).is_none() {
                return Err(ConfigError::Invalid(format!(
                    "{name} must be an absolute URL"
                )));
            }
        }
        let has_path = absolute(&resource_url)
            .is_some_and(|url| !url.path_string().trim_matches('/').is_empty());
        if !has_path {
            return Err(ConfigError::Invalid(
                "MCP_RESOURCE_URL needs a path, such as https://api.example.com/mcp".to_string(),
            ));
        }
        Ok(Self {
            resource_url,
            authorization_server,
            site_url: base("SITE_URL"),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn load(values: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let values: HashMap<&str, &str> = values.iter().copied().collect();
        Config::from_lookup(|name| values.get(name).copied().unwrap_or_default().to_string())
    }

    #[test]
    fn the_resource_defaults_to_the_base_url() {
        let config = load(&[
            ("MCP_AUTHORIZATION_SERVER", " https://clerk.example.com/ "),
            ("BASE_URL", "https://api.example.com/"),
            ("SITE_URL", "https://www.example.com/"),
        ])
        .unwrap();
        assert_eq!(config.resource_url, "https://api.example.com/mcp");
        assert_eq!(config.authorization_server, "https://clerk.example.com");
        assert_eq!(config.site_url, "https://www.example.com");
        assert_eq!(
            resource_metadata_url(&config.resource_url),
            "https://api.example.com/.well-known/oauth-protected-resource/mcp"
        );
    }

    #[test]
    fn missing_or_bad_addresses_are_refused() {
        assert!(matches!(load(&[]), Err(ConfigError::NotConfigured)));
        let server = ("MCP_AUTHORIZATION_SERVER", "https://clerk.example.com");
        for values in [
            vec![server],
            vec![server, ("MCP_RESOURCE_URL", "/mcp")],
            vec![server, ("MCP_RESOURCE_URL", "https://api.example.com/")],
            vec![
                ("MCP_AUTHORIZATION_SERVER", "clerk"),
                ("BASE_URL", "https://a.test"),
            ],
        ] {
            assert!(
                matches!(load(&values), Err(ConfigError::Invalid(_))),
                "{values:?}"
            );
        }
    }
}
