use rt_articles::{GoUrl, id_from_slug};
use uuid::Uuid;

use super::ToolError;

pub fn parse_article_ref(reference: &str) -> Result<Uuid, ToolError> {
    let trimmed = reference.trim();
    let path = match GoUrl::parse(trimmed) {
        Some(parsed) if !parsed.host.is_empty() => parsed.path_string(),
        _ => trimmed.to_string(),
    };
    let segment = path
        .trim_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    Uuid::parse_str(segment)
        .ok()
        .or_else(|| id_from_slug(segment))
        .ok_or(ToolError::NoArticleRef)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_slugs_and_links_name_an_article() {
        let id = Uuid::new_v4();
        for reference in [
            id.to_string(),
            format!("  {id}  "),
            format!("some-headline-{id}"),
            format!("https://www.example.com/news/some-headline-{id}"),
            format!("https://www.example.com/news/some-headline-{id}/?ref=x#top"),
            format!("/news/{id}/"),
        ] {
            assert_eq!(parse_article_ref(&reference).unwrap(), id, "{reference}");
        }
        for reference in [
            "",
            "hello",
            "rates-fall-again",
            "https://www.example.com/news",
        ] {
            assert!(parse_article_ref(reference).is_err(), "{reference}");
        }
    }
}
