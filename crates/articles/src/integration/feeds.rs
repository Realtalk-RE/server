use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use reqwest::{Response, StatusCode, header};

use super::feed_time::parse_feed_time;
use super::feed_xml::{Element, parse_root};
use super::{USER_AGENT, read_capped};
use crate::application::FeedFetcher;
use crate::domain::{FeedItem, GoUrl};

const MAX_FEED_BODY_BYTES: usize = 5 << 20;
const FEED_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_RATE_LIMIT_WAIT: Duration = Duration::from_secs(5);
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(20);
const FEED_ACCEPT: &str =
    "application/rss+xml, application/atom+xml, application/xml;q=0.9, */*;q=0.5";
const MEDIA_NAMESPACE: &str = "http://search.yahoo.com/mrss/";

pub struct RssAtomFetcher {
    client: reqwest::Client,
}

impl RssAtomFetcher {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(FEED_REQUEST_TIMEOUT)
                .build()?,
        })
    }

    async fn send(&self, feed_url: &str) -> anyhow::Result<Response> {
        self.client
            .get(feed_url)
            .header(header::USER_AGENT, USER_AGENT)
            .header(header::ACCEPT, FEED_ACCEPT)
            .send()
            .await
            .with_context(|| format!("fetch feed {feed_url:?}"))
    }

    async fn get_feed(&self, feed_url: &str) -> anyhow::Result<Response> {
        let response = self.send(feed_url).await?;
        if response.status() != StatusCode::TOO_MANY_REQUESTS {
            return Ok(response);
        }
        let wait = rate_limit_wait(
            response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default(),
        );
        drop(response);
        tracing::warn!(feed = %feed_url, wait = %format!("{}s", wait.as_secs()), "Feed rate limited; retrying once");
        tokio::time::sleep(wait).await;
        self.send(feed_url).await
    }
}

#[async_trait]
impl FeedFetcher for RssAtomFetcher {
    async fn fetch_items(&self, feed_url: &str) -> anyhow::Result<Vec<FeedItem>> {
        let response = self.get_feed(feed_url).await?;
        let status = response.status().as_u16();
        if status >= 300 {
            bail!("fetch feed {feed_url:?}: status {status}");
        }
        let body = read_capped(response, MAX_FEED_BODY_BYTES)
            .await
            .with_context(|| format!("read feed {feed_url:?}"))?;
        parse_feed(&body, &outlet_from_url(feed_url))
            .ok_or_else(|| anyhow!("feed {feed_url:?} is not a recognizable RSS or Atom feed"))
    }
}

fn rate_limit_wait(retry_after: &str) -> Duration {
    match retry_after.trim().parse::<i64>() {
        Ok(seconds) if seconds >= 0 => Duration::from_secs(seconds as u64).min(MAX_RATE_LIMIT_WAIT),
        _ => DEFAULT_RATE_LIMIT_WAIT,
    }
}

pub fn outlet_from_url(url: &str) -> String {
    match GoUrl::parse(url) {
        Some(parsed) if !parsed.host.is_empty() => {
            let host = parsed.host_string();
            host.strip_prefix("www.").unwrap_or(&host).to_string()
        }
        _ => "source".to_string(),
    }
}

fn parse_feed(body: &[u8], default_outlet: &str) -> Option<Vec<FeedItem>> {
    let root = parse_root(body)?;
    let outlet = |title: String| {
        if title.is_empty() {
            default_outlet.to_string()
        } else {
            title
        }
    };
    let channels: Vec<&Element> = root.named("channel").collect();
    let items: Vec<&Element> = channels
        .iter()
        .flat_map(|channel| channel.named("item"))
        .collect();
    if !items.is_empty() {
        let title = channels
            .iter()
            .rev()
            .find(|channel| channel.named("title").next().is_some())
            .map(|channel| channel.child_text("title"))
            .unwrap_or_default();
        let outlet = outlet(title);
        return Some(
            items
                .into_iter()
                .filter_map(|item| rss_item(item, &outlet))
                .collect(),
        );
    }
    let entries: Vec<&Element> = root.named("entry").collect();
    if entries.is_empty() {
        return None;
    }
    let outlet = outlet(root.child_text("title"));
    Some(
        entries
            .into_iter()
            .filter_map(|entry| atom_entry(entry, &outlet))
            .collect(),
    )
}

fn rss_item(item: &Element, outlet: &str) -> Option<FeedItem> {
    let link = item.child_text("link").trim().to_string();
    if link.is_empty() {
        return None;
    }
    let mut source_outlet = outlet.to_string();
    let mut title = item.child_text("title").trim().to_string();
    let mut summary = item.child_text("description").trim().to_string();
    let source = item.child_text("source").trim().to_string();
    if !source.is_empty() {
        source_outlet = source.strip_prefix("www.").unwrap_or(&source).to_string();
        let suffix = format!(" - {source}");
        title = title
            .strip_suffix(&suffix)
            .unwrap_or(&title)
            .trim()
            .to_string();
        if summary.contains("<a ") {
            summary.clear();
        }
    }
    Some(FeedItem {
        source_url: link,
        source_outlet,
        title,
        summary,
        image_url: rss_picture_url(item),
        published_at: Some(parse_feed_time(&item.child_text("pubDate"))),
    })
}

fn atom_entry(entry: &Element, outlet: &str) -> Option<FeedItem> {
    let links: Vec<&Element> = entry.named("link").collect();
    let link = atom_alternate_link(&links);
    if link.is_empty() {
        return None;
    }
    Some(FeedItem {
        source_url: link,
        source_outlet: outlet.to_string(),
        title: entry.child_text("title").trim().to_string(),
        summary: entry.child_text("summary").trim().to_string(),
        image_url: atom_picture_url(entry, &links),
        published_at: Some(parse_feed_time(&entry.child_text("updated"))),
    })
}

fn first_link<'a>(elements: impl Iterator<Item = &'a Element>, attribute: &str) -> Option<String> {
    elements
        .map(|element| element.attribute(attribute).trim())
        .find(|link| !link.is_empty())
        .map(str::to_string)
}

fn is_image_type(media_type: &str) -> bool {
    media_type.trim().to_lowercase().starts_with("image/")
}

fn rss_picture_url(item: &Element) -> String {
    let contents = item.within(MEDIA_NAMESPACE, "content").filter(|content| {
        is_image_type(content.attribute("type"))
            || content.attribute("medium").eq_ignore_ascii_case("image")
    });
    first_link(contents, "url")
        .or_else(|| first_link(item.within(MEDIA_NAMESPACE, "thumbnail"), "url"))
        .or_else(|| {
            let enclosures = item
                .named("enclosure")
                .filter(|enclosure| is_image_type(enclosure.attribute("type")));
            first_link(enclosures, "url")
        })
        .unwrap_or_default()
}

fn atom_picture_url(entry: &Element, links: &[&Element]) -> String {
    let enclosures = links.iter().copied().filter(|link| {
        link.attribute("rel").eq_ignore_ascii_case("enclosure")
            && is_image_type(link.attribute("type"))
    });
    first_link(enclosures, "href")
        .or_else(|| first_link(entry.within(MEDIA_NAMESPACE, "thumbnail"), "url"))
        .unwrap_or_default()
}

fn atom_alternate_link(links: &[&Element]) -> String {
    links
        .iter()
        .find(|link| link.attribute("rel") == "alternate")
        .or_else(|| links.iter().find(|link| link.attribute("rel").is_empty()))
        .or_else(|| links.first())
        .map(|link| link.attribute("href").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
