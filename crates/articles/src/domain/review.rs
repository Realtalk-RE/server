#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewConfig {
    pub reviewer_clerk_ids: Vec<String>,
    pub editor_emails: Vec<String>,
}

impl ReviewConfig {
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> Self {
        Self {
            reviewer_clerk_ids: split_list(&lookup("ARTICLE_REVIEWERS")),
            editor_emails: split_list(&lookup("ARTICLE_EDITOR_EMAILS").to_lowercase()),
        }
    }
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_trimmed_and_emails_lowercased() {
        let config = ReviewConfig::from_lookup(|name| match name {
            "ARTICLE_REVIEWERS" => " user_A , ,user_b".to_string(),
            _ => "David@Example.com".to_string(),
        });
        assert_eq!(config.reviewer_clerk_ids, ["user_A", "user_b"]);
        assert_eq!(config.editor_emails, ["david@example.com"]);
    }
}
