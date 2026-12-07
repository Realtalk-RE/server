use serde::Deserialize;

use super::FeedItem;

pub const SOURCE_KIND_FEED: &str = "feed";
pub const SOURCE_KIND_X_LIST: &str = "x_list";

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Source {
    pub name: String,
    pub kind: String,
    pub url: String,
    pub broad: bool,
    pub outlet: String,
}

impl Source {
    pub fn label_outlet(&self, mut items: Vec<FeedItem>) -> Vec<FeedItem> {
        if !self.outlet.is_empty() {
            for item in &mut items {
                item.source_outlet = self.outlet.clone();
            }
        }
        items
    }
}

pub fn feed_sources(urls: &[String]) -> Vec<Source> {
    urls.iter()
        .map(|url| Source {
            name: url.clone(),
            kind: SOURCE_KIND_FEED.to_string(),
            url: url.clone(),
            ..Source::default()
        })
        .collect()
}
