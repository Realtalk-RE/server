pub mod apple;
pub mod bluesky;
pub mod http;
pub mod instagram;
pub mod x;
pub mod youtube;

use std::time::Duration;

use anyhow::{Context, bail};
use serde::de::DeserializeOwned;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BODY_BYTES: usize = 5 << 20;
const MAX_ERROR_CHARS: usize = 200;
const USER_AGENT: &str = "RealTalkNewsBot/1.0 (+https://www.realtalkrealestate.com)";

fn client() -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent(USER_AGENT)
        .build()
        .context("build HTTP client")
}

async fn get_json<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> anyhow::Result<T> {
    let mut response = request.send().await.map_err(reqwest::Error::without_url)?;
    let status = response.status();
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BODY_BYTES {
            bail!("the answer is too large");
        }
    }
    if !status.is_success() {
        let reason: String = String::from_utf8_lossy(&body)
            .chars()
            .take(MAX_ERROR_CHARS)
            .collect();
        bail!("status {}: {reason}", status.as_u16());
    }
    serde_json::from_slice(&body).context("read the answer")
}

#[cfg(test)]
mod testing {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::extract::Request;
    use axum::http::StatusCode;

    use crate::application::Fetched;
    use crate::domain::{Account, Platform};

    pub type Calls = Arc<Mutex<Vec<(String, Option<String>)>>>;

    pub async fn serve(
        answer: fn(&str) -> (u16, String),
        secret_header: &'static str,
    ) -> (String, Calls) {
        let calls: Calls = Arc::default();
        let log = calls.clone();
        let router = Router::new().fallback(move |request: Request| {
            let log = log.clone();
            async move {
                let target = request.uri().to_string();
                let secret = request
                    .headers()
                    .get(secret_header)
                    .map(|value| value.to_str().unwrap().to_string());
                log.lock().unwrap().push((target.clone(), secret));
                let (status, body) = answer(&target);
                (StatusCode::from_u16(status).unwrap(), body)
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await });
        (format!("http://{address}"), calls)
    }

    pub fn account(platform: Platform, handle: &str) -> Account {
        Account {
            platform,
            handle: handle.to_string(),
            url: format!("https://page.test/{handle}"),
            title: String::new(),
            feed: String::new(),
        }
    }

    pub fn of<'a>(fetched: &'a [Fetched], handle: &str) -> &'a Fetched {
        fetched.iter().find(|one| one.handle == handle).unwrap()
    }
}
