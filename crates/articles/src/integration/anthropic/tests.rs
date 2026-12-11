use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use serde_json::{Value, json};

use super::*;

type Seen = Arc<Mutex<Option<(HeaderMap, Value)>>>;

async fn rewrite_against(
    status: u16,
    response: String,
    workspace: &str,
) -> (anyhow::Result<RewrittenArticle>, Seen) {
    let seen = Seen::default();
    let recorder = seen.clone();
    let router = Router::new().route(
        "/v1/messages",
        post(move |headers: HeaderMap, body: Bytes| {
            let request = serde_json::from_slice(&body).unwrap();
            *recorder.lock().unwrap() = Some((headers, request));
            async move { (StatusCode::from_u16(status).unwrap(), response) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    let config = Config {
        anthropic_api_key: "sk-test".to_string(),
        anthropic_model: "claude-test".to_string(),
        anthropic_workspace_id: workspace.to_string(),
    };
    let rewriter = AnthropicRewriter::new(config)
        .unwrap()
        .with_endpoint(format!("http://{address}/v1/messages"));
    let item = FeedItem {
        source_outlet: "Example Outlet".to_string(),
        title: "Title %s".to_string(),
        summary: "Summary".to_string(),
        ..FeedItem::default()
    };
    (rewriter.rewrite(&item).await, seen)
}

fn reply(text: &str) -> String {
    json!({"stop_reason": "end_turn", "content": [
        {"type": "thinking", "text": ""},
        {"type": "text", "text": text},
    ]})
    .to_string()
}

#[test]
fn config_needs_an_api_key() {
    assert!(Config::from_lookup(|_| String::new()).is_err());
    let config = Config::from_lookup(|name| match name {
        "ANTHROPIC_API_KEY" => " key ".to_string(),
        _ => String::new(),
    })
    .unwrap();
    assert_eq!(config.anthropic_api_key, "key");
    assert_eq!(config.anthropic_model, DEFAULT_MODEL);
}

#[tokio::test]
async fn requests_carry_the_key_voice_and_prompt() {
    let text = r#"{"topic":"Policy","headline":"h","dek":"d","sentiment":"down","sentiment_label":"New","sections":[{"heading":"","paragraphs":["One."]}]}"#;
    let (result, seen) = rewrite_against(200, reply(text), "wrkspc_1").await;
    let result = result.unwrap();
    assert_eq!(
        (result.topic.as_str(), result.sentiment.as_str()),
        ("Policy", "down")
    );
    assert_eq!(result.body, vec![Block::text("One.")]);
    let (headers, request) = seen.lock().unwrap().clone().unwrap();
    assert_eq!(headers["x-api-key"], "sk-test");
    assert_eq!(headers["anthropic-version"], API_VERSION);
    assert_eq!(headers["anthropic-workspace-id"], "wrkspc_1");
    assert_eq!(request["model"], "claude-test");
    assert_eq!(request["max_tokens"], 8192);
    assert_eq!(request["system"][0]["text"], DAVID_VOICE);
    assert_eq!(request["system"][0]["cache_control"]["type"], "ephemeral");
    let prompt = request["messages"][0]["content"].as_str().unwrap();
    for expected in [
        "byline \"RealTalk Staff\"",
        "No \"I\"",
        "never mention David",
        "No hypothetical numbers",
        "Source outlet: Example Outlet\nSource title: Title %s\nSource summary: Summary\n",
        "Local, Market, Policy, Rates, Investing.",
    ] {
        assert!(prompt.contains(expected), "{expected}");
    }
}

#[tokio::test]
async fn failures_are_errors() {
    let (result, seen) = rewrite_against(401, "denied".to_string(), "").await;
    assert_eq!(
        result.unwrap_err().to_string(),
        "rewrite request failed with status 401: denied"
    );
    let (headers, _) = seen.lock().unwrap().clone().unwrap();
    assert!(!headers.contains_key("anthropic-workspace-id"));
    for (body, expected) in [
        (
            r#"{"stop_reason":"max_tokens","content":[]}"#,
            "rewrite ran past 8192 output tokens",
        ),
        (
            r#"{"stop_reason":"refusal"}"#,
            "model declined to rewrite this item",
        ),
        (r#"{"content":null}"#, "rewrite response had no text"),
    ] {
        let (result, _) = rewrite_against(200, body.to_string(), "").await;
        assert_eq!(result.unwrap_err().to_string(), expected);
    }
}

#[test]
fn outputs_are_checked() {
    let cases = [
        (
            r#"{"topic":"Market","headline":"h","dek":"d","sentiment":"up"}"#,
            "Market",
            "up",
        ),
        (
            "```json\n{\"topic\":\"Rates\",\"headline\":\"h\",\"dek\":\"d\",\"sentiment\":\"down\"}\n```",
            "Rates",
            "down",
        ),
        (
            r#"{"topic":"Weather","headline":"h","dek":"d"}"#,
            "Investing",
            "",
        ),
        (
            r#"{"topic":"Local","headline":"h","dek":"d","sentiment":"sideways"}"#,
            "Local",
            "",
        ),
    ];
    for (text, topic, sentiment) in cases {
        let output = parse_rewrite_output(text).unwrap();
        assert_eq!(
            (output.topic.as_str(), output.sentiment.as_str()),
            (topic, sentiment)
        );
    }
    for text in [r#"{"headline":"","dek":"d"}"#, "not json at all", "null"] {
        assert!(parse_rewrite_output(text).is_err(), "{text}");
    }
}

#[test]
fn bodies_are_capped_and_headings_alone_say_nothing() {
    let section = |heading: &str, paragraphs: Vec<&str>| {
        Some(OutputSection {
            heading: heading.to_string(),
            paragraphs: paragraphs
                .into_iter()
                .map(|text| Some(text.to_string()))
                .collect(),
        })
    };
    assert!(body_from_sections(vec![section("Only", vec!["  "])]).is_empty());
    let long = "é".repeat(2000);
    let blocks = body_from_sections(vec![section(&long, vec![&long; 30])]);
    assert_eq!(blocks.len(), MAX_BODY_BLOCKS);
    assert_eq!(blocks[0].heading.chars().count(), 120);
    assert_eq!(blocks[1].text.chars().count(), 1200);
    assert!(DAVID_VOICE.contains("<style_guide>") && DAVID_VOICE.contains("<examples>"));
}

#[tokio::test]
async fn items_that_are_not_real_estate_are_rejected() {
    let (result, _) = rewrite_against(200, reply(r#"{"real_estate": false}"#), "").await;
    assert!(result.unwrap_err().is::<NotRealEstate>());
}
