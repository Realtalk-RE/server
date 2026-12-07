use std::time::Duration;

use async_trait::async_trait;
use reqwest::header;
use serde::Serialize;

use crate::application::EmailSender;

const RESEND_ENDPOINT: &str = "https://api.resend.com/emails";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = "realtalk-server";
const MAX_ERROR_BODY: usize = 4096;

#[derive(Clone)]
pub struct Config {
    pub api_key: String,
    pub from: String,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> anyhow::Result<Self> {
        let api_key = lookup("RESEND_API_KEY").trim().to_string();
        anyhow::ensure!(!api_key.is_empty(), "RESEND_API_KEY is required");
        let from = lookup("RESEND_FROM_ADDRESS").trim().to_string();
        anyhow::ensure!(!from.is_empty(), "RESEND_FROM_ADDRESS is required");
        Ok(Self { api_key, from })
    }
}

pub struct ResendEmailSender {
    config: Config,
    endpoint: String,
    client: reqwest::Client,
}

impl ResendEmailSender {
    pub fn new(config: Config) -> anyhow::Result<Self> {
        Self::with_endpoint(config, RESEND_ENDPOINT.to_string())
    }

    pub fn with_endpoint(config: Config, endpoint: String) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .user_agent(USER_AGENT)
            .build()?;
        Ok(Self {
            config,
            endpoint,
            client,
        })
    }
}

#[derive(Serialize)]
struct SendEmailRequest<'a> {
    from: &'a str,
    to: [&'a str; 1],
    subject: &'a str,
    html: &'a str,
}

#[async_trait]
impl EmailSender for ResendEmailSender {
    async fn send_email(&self, to: &str, subject: &str, html_body: &str) -> anyhow::Result<()> {
        let mut response = self
            .client
            .post(&self.endpoint)
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", self.config.api_key),
            )
            .json(&SendEmailRequest {
                from: &self.config.from,
                to: [to],
                subject,
                html: html_body,
            })
            .send()
            .await
            .map_err(|error| anyhow::anyhow!("send resend request: {error}"))?;

        let status = response.status().as_u16();
        if status < 300 {
            return Ok(());
        }
        let mut body = Vec::new();
        while body.len() < MAX_ERROR_BODY {
            match response.chunk().await {
                Ok(Some(chunk)) => body.extend_from_slice(&chunk),
                _ => break,
            }
        }
        body.truncate(MAX_ERROR_BODY);
        anyhow::bail!(
            "resend request failed with status {status}: {}",
            String::from_utf8_lossy(&body)
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Bytes;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;

    use super::*;

    fn config() -> Config {
        Config {
            api_key: "re_123".into(),
            from: "hello@realtalk.test".into(),
        }
    }

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{address}/emails")
    }

    #[test]
    fn config_requires_all_settings() {
        let lookup = |missing: &'static str| {
            move |name: &str| {
                if name == missing {
                    " ".to_string()
                } else {
                    "value".to_string()
                }
            }
        };
        assert!(Config::from_lookup(lookup("")).is_ok());
        assert!(Config::from_lookup(lookup("RESEND_API_KEY")).is_err());
        assert!(Config::from_lookup(lookup("RESEND_FROM_ADDRESS")).is_err());
    }

    #[tokio::test]
    async fn sends_the_expected_request() {
        let seen: Arc<Mutex<Option<(HeaderMap, Bytes)>>> = Arc::default();
        let recorded = seen.clone();
        let endpoint = serve(Router::new().route(
            "/emails",
            post(move |headers: HeaderMap, body: Bytes| async move {
                *recorded.lock().unwrap() = Some((headers, body));
                StatusCode::OK
            }),
        ))
        .await;

        ResendEmailSender::with_endpoint(config(), endpoint)
            .unwrap()
            .send_email("buyer@example.com", "Payment received", "<p>Thanks</p>")
            .await
            .unwrap();

        let (headers, body) = seen.lock().unwrap().take().unwrap();
        assert_eq!(headers["authorization"], "Bearer re_123");
        assert_eq!(headers["content-type"], "application/json");
        assert_eq!(headers["user-agent"], USER_AGENT);
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "from": "hello@realtalk.test",
                "to": ["buyer@example.com"],
                "subject": "Payment received",
                "html": "<p>Thanks</p>",
            })
        );
    }

    #[tokio::test]
    async fn a_failure_status_is_an_error() {
        let endpoint = serve(Router::new().route(
            "/emails",
            post(|| async { (StatusCode::UNAUTHORIZED, "no") }),
        ))
        .await;
        let error = ResendEmailSender::with_endpoint(config(), endpoint)
            .unwrap()
            .send_email("buyer@example.com", "Subject", "<p>Body</p>")
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "resend request failed with status 401: no"
        );
    }
}
