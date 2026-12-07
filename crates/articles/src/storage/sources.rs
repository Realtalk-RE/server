use anyhow::{Context, bail};

use crate::domain::{SOURCE_KIND_FEED, SOURCE_KIND_X_LIST, Source};

const DEFAULT_SOURCES_JSON: &str = include_str!("../../data/sources.json");

pub fn default_sources() -> anyhow::Result<Vec<Source>> {
    parse_sources(DEFAULT_SOURCES_JSON)
}

fn parse_sources(raw: &str) -> anyhow::Result<Vec<Source>> {
    let sources: Vec<Source> = serde_json::from_str(raw).context("parse sources.json")?;
    for (index, source) in sources.iter().enumerate() {
        if source.kind != SOURCE_KIND_FEED && source.kind != SOURCE_KIND_X_LIST {
            bail!("sources.json entry {index}: unknown kind {:?}", source.kind);
        }
        if source.url.trim().is_empty() {
            bail!("sources.json entry {index}: url is required");
        }
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checked_in_sources_are_valid() {
        let sources = default_sources().unwrap();
        assert!(sources.len() > 5);
        assert!(
            sources
                .iter()
                .any(|source| source.kind == SOURCE_KIND_X_LIST)
        );
    }

    #[test]
    fn bad_entries_are_named() {
        let error = parse_sources(r#"[{"kind":"rss","url":"u"}]"#).unwrap_err();
        assert_eq!(
            error.to_string(),
            "sources.json entry 0: unknown kind \"rss\""
        );
        let error = parse_sources(r#"[{"kind":"feed","url":" "}]"#).unwrap_err();
        assert_eq!(error.to_string(), "sources.json entry 0: url is required");
    }

    #[test]
    fn one_combined_trade_press_query() {
        let sites = [
            "site%3Aglobest.com",
            "site%3Apei-privaterealestate.com",
            "site%3Atherealdeal.com",
        ];
        let combined = default_sources()
            .unwrap()
            .into_iter()
            .filter(|source| source.kind == SOURCE_KIND_FEED)
            .filter(|source| sites.iter().all(|site| source.url.contains(site)))
            .count();
        assert_eq!(combined, 1);
    }
}
