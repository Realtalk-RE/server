use chrono::TimeDelta;
use uuid::Uuid;

pub(crate) const DEFAULT_DIGEST_WINDOW: TimeDelta = TimeDelta::hours(24);
pub(crate) const MAX_DIGEST_ARTICLES: usize = 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DigestArticle {
    pub id: Uuid,
    pub headline: String,
    pub dek: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DigestResult {
    pub articles: usize,
    pub recipients: usize,
    pub sent: usize,
    pub skipped: usize,
    pub failed: usize,
}

pub(crate) fn digest_subject(articles: &[DigestArticle]) -> String {
    match articles {
        [only] => only.headline.clone(),
        _ => format!("{} new articles on RealTalk", articles.len()),
    }
}

pub(crate) fn digest_body(site_url: &str, articles: &[DigestArticle]) -> String {
    let site = escape_html(site_url);
    let mut body: String = articles
        .iter()
        .map(|article| {
            format!(
                r#"<h2><a href="{site}{}">{}</a></h2><p>{}</p>"#,
                escape_html(&article.path),
                escape_html(&article.headline),
                escape_html(&article.dek),
            )
        })
        .collect();
    body.push_str(&format!(
        r#"<p>You get these because Article emails is on in your settings. <a href="{site}/me/settings/notify">Turn it off</a>.</p>"#
    ));
    body
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '\'' => escaped.push_str("&#39;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&#34;"),
            other => escaped.push(other),
        }
    }
    escaped
}
