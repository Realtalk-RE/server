pub fn parse_allowed_origins(raw: &str) -> anyhow::Result<Vec<String>> {
    let origins: Option<Vec<String>> = serde_json::from_str(raw)?;
    Ok(origins.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_a_json_list() {
        assert_eq!(
            parse_allowed_origins(r#"["https://a.test"]"#).unwrap(),
            ["https://a.test"]
        );
        assert!(parse_allowed_origins("null").unwrap().is_empty());
        assert!(parse_allowed_origins("").is_err());
        assert!(parse_allowed_origins("https://a.test").is_err());
    }
}
