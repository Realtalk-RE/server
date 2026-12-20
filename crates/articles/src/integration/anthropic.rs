use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use reqwest::header;
use serde::{Deserialize, Serialize};

use super::read_capped;
use crate::application::{NotRealEstate, Rewriter};
use crate::domain::{Block, FeedItem, RewrittenArticle, TOPICS, clip};

const ENDPOINT: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";
const DEFAULT_MODEL: &str = "claude-sonnet-5-5";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_TOKENS: u32 = 8192;
const MAX_BODY_BLOCKS: usize = 16;
const MAX_BLOCK_CHARS: usize = 1200;
const MAX_HEADING_CHARS: usize = 120;
const MAX_ERROR_BODY_BYTES: usize = 4096;
const FALLBACK_TOPIC: &str = "Investing";
const DAVID_VOICE: &str = include_str!("../../data/david_voice.txt");
const PROMPT_TEMPLATE: &str = include_str!("../../data/rewrite_prompt.txt");

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("ANTHROPIC_API_KEY is required")]
    MissingApiKey,
}

#[derive(Clone, Default)]
pub struct Config {
    pub anthropic_api_key: String,
    pub anthropic_model: String,
    pub anthropic_workspace_id: String,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> Result<Self, ConfigError> {
        let trimmed = |name: &str| lookup(name).trim().to_string();
        let anthropic_api_key = trimmed("ANTHROPIC_API_KEY");
        if anthropic_api_key.is_empty() {
            return Err(ConfigError::MissingApiKey);
        }
        let mut anthropic_model = trimmed("ANTHROPIC_MODEL");
        if anthropic_model.is_empty() {
            anthropic_model = DEFAULT_MODEL.to_string();
        }
        Ok(Self {
            anthropic_api_key,
            anthropic_model,
            anthropic_workspace_id: trimmed("ANTHROPIC_WORKSPACE_ID"),
        })
    }
}

#[derive(Serialize)]
struct MessagesRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    system: [SystemBlock; 1],
    messages: [Message<'a>; 1],
}

#[derive(Serialize)]
struct SystemBlock {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'static str,
    cache_control: CacheControl,
}

#[derive(Serialize)]
struct CacheControl {
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'static str,
    content: &'a str,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct MessagesResponse {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    stop_reason: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    content: Vec<ContentBlock>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ContentBlock {
    #[serde(rename = "type", deserialize_with = "rt_core::web::null_as_default")]
    kind: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    text: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RewriteOutput {
    real_estate: Option<bool>,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    topic: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    headline: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    dek: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    sentiment: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    sentiment_label: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    sections: Vec<Option<OutputSection>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct OutputSection {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    heading: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    paragraphs: Vec<Option<String>>,
}

pub struct AnthropicRewriter {
    config: Config,
    endpoint: String,
    client: reqwest::Client,
}

impl AnthropicRewriter {
    pub fn new(config: Config) -> anyhow::Result<Self> {
        Ok(Self {
            config,
            endpoint: ENDPOINT.to_string(),
            client: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()?,
        })
    }

    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }
}

#[async_trait]
impl Rewriter for AnthropicRewriter {
    async fn rewrite(&self, item: &FeedItem) -> anyhow::Result<RewrittenArticle> {
        let prompt = build_rewrite_prompt(item);
        let mut request = self
            .client
            .post(&self.endpoint)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-api-key", &self.config.anthropic_api_key)
            .header("anthropic-version", API_VERSION)
            .json(&MessagesRequest {
                model: &self.config.anthropic_model,
                max_tokens: MAX_TOKENS,
                system: [SystemBlock {
                    kind: "text",
                    text: DAVID_VOICE,
                    cache_control: CacheControl { kind: "ephemeral" },
                }],
                messages: [Message {
                    role: "user",
                    content: &prompt,
                }],
            });
        if !self.config.anthropic_workspace_id.is_empty() {
            request = request.header(
                "anthropic-workspace-id",
                &self.config.anthropic_workspace_id,
            );
        }
        let response = request.send().await.context("send rewrite request")?;
        let status = response.status().as_u16();
        if status >= 300 {
            let body = read_capped(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            bail!(
                "rewrite request failed with status {status}: {}",
                String::from_utf8_lossy(&body)
            );
        }
        let body = response.bytes().await.context("decode rewrite response")?;
        let decoded: MessagesResponse = serde_json::Deserializer::from_slice(&body)
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("decode rewrite response: EOF"))?
            .context("decode rewrite response")?;
        match decoded.stop_reason.as_str() {
            "max_tokens" => bail!("rewrite ran past {MAX_TOKENS} output tokens"),
            "refusal" => bail!("model declined to rewrite this item"),
            _ => {}
        }
        let text: String = decoded
            .content
            .iter()
            .filter(|block| block.kind == "text")
            .map(|block| block.text.as_str())
            .collect();
        if text.trim().is_empty() {
            bail!("rewrite response had no text");
        }
        let output = parse_rewrite_output(&text).context("parse rewrite output")?;
        if output.real_estate == Some(false) {
            return Err(NotRealEstate.into());
        }
        let body = body_from_sections(output.sections);
        Ok(RewrittenArticle {
            topic: output.topic,
            headline: output.headline,
            dek: output.dek,
            sentiment: output.sentiment,
            sentiment_label: output.sentiment_label,
            body,
        })
    }
}

fn body_from_sections(sections: Vec<Option<OutputSection>>) -> Vec<Block> {
    let mut blocks = Vec::new();
    for section in sections.into_iter().map(Option::unwrap_or_default) {
        let heading = clip(section.heading.trim(), MAX_HEADING_CHARS);
        if !heading.is_empty() {
            if blocks.len() >= MAX_BODY_BLOCKS {
                break;
            }
            blocks.push(Block::heading(heading));
        }
        for paragraph in section.paragraphs {
            let text = clip(paragraph.unwrap_or_default().trim(), MAX_BLOCK_CHARS);
            if text.is_empty() {
                continue;
            }
            if blocks.len() >= MAX_BODY_BLOCKS {
                break;
            }
            blocks.push(Block::text(text));
        }
    }
    if blocks.iter().all(|block| block.text.is_empty()) {
        blocks.clear();
    }
    blocks
}

fn build_rewrite_prompt(item: &FeedItem) -> String {
    let topics = TOPICS.join(", ");
    let values = [
        item.source_outlet.as_str(),
        item.title.as_str(),
        item.summary.as_str(),
        topics.as_str(),
    ];
    let mut values = values.into_iter();
    let mut parts = PROMPT_TEMPLATE.split("%s");
    let mut prompt = parts.next().unwrap_or_default().to_string();
    for part in parts {
        prompt.push_str(values.next().unwrap_or_default());
        prompt.push_str(part);
    }
    prompt
}

fn parse_rewrite_output(text: &str) -> anyhow::Result<RewriteOutput> {
    let text = text.trim();
    let text = text.strip_prefix("```json").unwrap_or(text);
    let text = text.strip_prefix("```").unwrap_or(text);
    let text = text.strip_suffix("```").unwrap_or(text).trim();
    let mut output = serde_json::from_str::<Option<RewriteOutput>>(text)
        .context("invalid JSON")?
        .unwrap_or_default();
    if output.real_estate != Some(false) && (output.headline.is_empty() || output.dek.is_empty()) {
        bail!("rewrite output is missing headline or dek");
    }
    if !TOPICS.contains(&output.topic.as_str()) {
        output.topic = FALLBACK_TOPIC.to_string();
    }
    if output.sentiment != "up" && output.sentiment != "down" {
        output.sentiment.clear();
    }
    Ok(output)
}

#[cfg(test)]
mod tests;
