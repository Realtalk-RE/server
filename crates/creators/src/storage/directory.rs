use anyhow::Context;

use crate::domain::{Concept, Creator, validate_concepts, validate_creators};

const CREATORS_JSON: &str = include_str!("../../data/creators.json");
const CONCEPTS_JSON: &str = include_str!("../../data/concepts.json");

pub fn default_creators() -> anyhow::Result<Vec<Creator>> {
    let creators: Vec<Creator> =
        serde_json::from_str(CREATORS_JSON).context("parse creators.json")?;
    validate_creators(&creators).context("creators.json")?;
    Ok(creators)
}

pub fn default_concepts() -> anyhow::Result<Vec<Concept>> {
    let concepts: Vec<Concept> =
        serde_json::from_str(CONCEPTS_JSON).context("parse concepts.json")?;
    validate_concepts(&concepts).context("concepts.json")?;
    Ok(concepts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Platform;

    #[test]
    fn the_checked_in_concepts_are_valid() {
        assert!(default_concepts().unwrap().len() >= 20);
    }

    #[test]
    fn the_checked_in_directory_is_valid() {
        let creators = default_creators().unwrap();
        assert!(creators.len() >= 20);
        for platform in [Platform::Youtube, Platform::Podcast, Platform::Blog] {
            let pulled = creators
                .iter()
                .flat_map(|creator| &creator.accounts)
                .filter(|account| account.platform == platform && account.is_pulled())
                .count();
            assert!(pulled > 0, "{}", platform.as_str());
        }
    }
}
