use std::collections::HashMap;

use anyhow::anyhow;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{client, get_json};
use crate::application::{Fetched, PostSource};
use crate::domain::{Account, Entry};

const BASE_URL: &str = "https://api.x.com/2";
const MAX_QUERY_CHARS: usize = 512;
const QUERY_RULES: &str = " -is:reply -is:retweet";
const POSTS_PER_QUERY: &str = "100";

pub struct XSource {
    bearer_token: String,
    base_url: String,
    client: reqwest::Client,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Search {
    data: Vec<Tweet>,
    includes: Includes,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Includes {
    users: Vec<User>,
    media: Vec<Media>,
}

#[derive(Deserialize)]
struct Tweet {
    id: String,
    text: String,
    author_id: String,
    created_at: DateTime<Utc>,
    note_tweet: Option<LongText>,
    attachments: Option<Attachments>,
}

#[derive(Deserialize)]
struct LongText {
    text: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Attachments {
    media_keys: Vec<String>,
}

#[derive(Deserialize)]
struct User {
    id: String,
    username: String,
}

#[derive(Deserialize)]
struct Media {
    media_key: String,
    url: Option<String>,
    preview_image_url: Option<String>,
}

impl XSource {
    pub fn new(bearer_token: impl Into<String>) -> anyhow::Result<Self> {
        Ok(Self {
            bearer_token: bearer_token.into(),
            base_url: BASE_URL.to_string(),
            client: client()?,
        })
    }

    async fn search(&self, accounts: &[Account]) -> anyhow::Result<HashMap<String, Vec<Entry>>> {
        let query = query_for(accounts);
        let found: Search = get_json(
            self.client
                .get(format!("{}/tweets/search/recent", self.base_url))
                .query(&[
                    ("query", query.as_str()),
                    ("max_results", POSTS_PER_QUERY),
                    (
                        "tweet.fields",
                        "created_at,author_id,note_tweet,attachments",
                    ),
                    ("expansions", "author_id,attachments.media_keys"),
                    ("user.fields", "username"),
                    ("media.fields", "url,preview_image_url"),
                ])
                .bearer_auth(&self.bearer_token),
        )
        .await?;
        Ok(by_author(found))
    }
}

fn query_for(accounts: &[Account]) -> String {
    let from: Vec<String> = accounts
        .iter()
        .map(|account| format!("from:{}", account.handle))
        .collect();
    format!("({}){QUERY_RULES}", from.join(" OR "))
}

fn batches(accounts: &[Account]) -> Vec<&[Account]> {
    let mut batches = Vec::new();
    let mut start = 0;
    for end in 1..=accounts.len() {
        if end - start > 1 && query_for(&accounts[start..end]).len() > MAX_QUERY_CHARS {
            batches.push(&accounts[start..end - 1]);
            start = end - 1;
        }
    }
    if start < accounts.len() {
        batches.push(&accounts[start..]);
    }
    batches
}

fn by_author(found: Search) -> HashMap<String, Vec<Entry>> {
    let names: HashMap<String, String> = found
        .includes
        .users
        .into_iter()
        .map(|user| (user.id, user.username))
        .collect();
    let pictures: HashMap<String, String> = found
        .includes
        .media
        .into_iter()
        .filter_map(|media| Some((media.media_key, media.url.or(media.preview_image_url)?)))
        .collect();
    let mut posts: HashMap<String, Vec<Entry>> = HashMap::new();
    for tweet in found.data {
        let Some(name) = names.get(&tweet.author_id) else {
            continue;
        };
        let image_url = tweet
            .attachments
            .unwrap_or_default()
            .media_keys
            .iter()
            .find_map(|key| pictures.get(key))
            .cloned()
            .unwrap_or_default();
        posts.entry(name.to_lowercase()).or_default().push(Entry {
            url: format!("https://x.com/{name}/status/{}", tweet.id),
            id: tweet.id,
            title: String::new(),
            text: without_short_links(&tweet.note_tweet.map_or(tweet.text, |long| long.text)),
            image_url,
            published_at: tweet.created_at,
        });
    }
    posts
}

fn without_short_links(text: &str) -> String {
    text.split_whitespace()
        .filter(|word| !word.starts_with("https://t.co/"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[async_trait]
impl PostSource for XSource {
    async fn recent(&self, accounts: &[Account]) -> Vec<Fetched> {
        let mut fetched = Vec::with_capacity(accounts.len());
        for batch in batches(accounts) {
            let found = self.search(batch).await;
            for account in batch {
                fetched.push(Fetched {
                    handle: account.handle.clone(),
                    entries: match &found {
                        Ok(posts) => Ok(posts
                            .get(&account.handle.to_lowercase())
                            .cloned()
                            .unwrap_or_default()),
                        Err(error) => Err(anyhow!("{error:#}")),
                    },
                });
            }
        }
        fetched
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{account, of, serve};
    use super::*;
    use crate::domain::Platform;

    #[test]
    fn long_directories_split_into_short_queries() {
        let accounts: Vec<_> = (0..60)
            .map(|n| account(Platform::X, &format!("investor_{n:05}")))
            .collect();
        let batches = batches(&accounts);
        assert!(batches.len() > 1);
        assert!(
            batches
                .iter()
                .all(|b| query_for(b).len() <= MAX_QUERY_CHARS)
        );
        assert_eq!(batches.concat(), accounts);
        assert!(super::batches(&[]).is_empty());
    }

    #[tokio::test]
    async fn one_search_covers_every_account() {
        let answer = |_: &str| {
            let body = r#"{"data":[
              {"id":"5","text":"Rents up https://t.co/a","author_id":"9","created_at":"2026-12-27T10:00:00.000Z","attachments":{"media_keys":["m"]}},
              {"id":"4","text":"Short…","author_id":"9","created_at":"2026-12-26T10:00:00.000Z","note_tweet":{"text":"The long version"}}],
              "includes":{"users":[{"id":"9","username":"CoachCase","name":"C"}],"media":[{"media_key":"m","type":"video","preview_image_url":"https://pbs.twimg.com/a.jpg"}]},
              "meta":{"result_count":2}}"#;
            (200, body.to_string())
        };
        let (base_url, calls) = serve(answer, "authorization").await;
        let source = XSource {
            base_url,
            ..XSource::new("secret").unwrap()
        };
        let accounts = ["coachcase", "quiet"].map(|handle| account(Platform::X, handle));
        let fetched = source.recent(&accounts).await;
        let posts = of(&fetched, "coachcase").entries.as_ref().unwrap();
        assert_eq!(posts[0].url, "https://x.com/CoachCase/status/5");
        assert_eq!(posts[0].text, "Rents up");
        assert_eq!(posts[0].image_url, "https://pbs.twimg.com/a.jpg");
        assert_eq!(posts[1].text, "The long version");
        assert!(of(&fetched, "quiet").entries.as_ref().unwrap().is_empty());
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1.as_deref(), Some("Bearer secret"));
    }

    #[tokio::test]
    async fn an_empty_or_failed_search_is_not_confused() {
        let empty = |_: &str| (200, r#"{"meta":{"result_count":0}}"#.to_string());
        let failed = |_: &str| (429, "slow down".to_string());
        let accounts = [account(Platform::X, "coach")];
        let (base_url, _) = serve(empty, "authorization").await;
        let source = XSource {
            base_url,
            ..XSource::new("t").unwrap()
        };
        assert!(source.recent(&accounts).await[0].entries.is_ok());
        let (base_url, _) = serve(failed, "authorization").await;
        let source = XSource { base_url, ..source };
        let error = source
            .recent(&accounts)
            .await
            .remove(0)
            .entries
            .unwrap_err();
        assert_eq!(error.to_string(), "status 429: slow down");
    }
}
