use std::collections::HashSet;

use rt_ads::parse_go_url;

#[derive(Debug, Clone, Default)]
pub struct ReturnOrigins {
    allowed: HashSet<String>,
    fallback: String,
}

impl ReturnOrigins {
    pub fn new(allowed_origins: &[String]) -> Self {
        Self {
            allowed: allowed_origins
                .iter()
                .map(|origin| origin.trim_end_matches('/').to_string())
                .collect(),
            fallback: default_web_origin(allowed_origins),
        }
    }

    pub fn resolve(&self, origin: &str, referer: &str) -> String {
        let referer_origin = parse_go_url(referer)
            .filter(|url| !url.scheme.is_empty() && !url.host.is_empty())
            .map(|url| format!("{}://{}", url.scheme, url.host));
        [Some(origin), referer_origin.as_deref()]
            .into_iter()
            .flatten()
            .map(|candidate| candidate.trim_end_matches('/'))
            .find(|candidate| !candidate.is_empty() && self.allowed.contains(*candidate))
            .map_or_else(|| self.fallback.clone(), str::to_string)
    }
}

fn default_web_origin(allowed_origins: &[String]) -> String {
    let origins = || {
        allowed_origins
            .iter()
            .map(|origin| origin.trim_end_matches('/'))
            .filter(|origin| !origin.is_empty())
    };
    origins()
        .find(|origin| {
            parse_go_url(origin).is_some_and(|url| {
                url.scheme == "https" && !matches!(url.hostname(), "localhost" | "127.0.0.1")
            })
        })
        .or_else(|| origins().next())
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allowed_origins_are_trusted() {
        let origins = ReturnOrigins::new(&[
            "http://localhost:5173/".into(),
            "https://realtalkrealestate.com".into(),
        ]);
        let public = "https://realtalkrealestate.com";
        for (origin, referer, expected) in [
            (public, "", public),
            ("http://localhost:5173", "", "http://localhost:5173"),
            ("", "https://realtalkrealestate.com/membership?x=1", public),
            (
                "",
                "http://localhost:5173/membership",
                "http://localhost:5173",
            ),
            ("https://evil.example", "", public),
            ("", "https://evil.example/membership", public),
            ("", "", public),
        ] {
            assert_eq!(origins.resolve(origin, referer), expected);
        }
    }

    #[test]
    fn local_only_configurations_use_the_first_origin() {
        assert_eq!(
            default_web_origin(&[
                "http://localhost:5173/".into(),
                "http://localhost:4173".into()
            ]),
            "http://localhost:5173"
        );
        assert_eq!(default_web_origin(&[]), "");
    }
}
