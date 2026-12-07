use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{TimeDelta, Utc};
use futures::StreamExt;
use rt_articles::{EditAuthor, EditChannel, EditorCheck};
use rt_auth::{OAuthError, OAuthIdentity};
use rt_core::accounts::{Viewer, deterministic_id};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{HttpHandler, routes};
use crate::application::test_support::{FakeEditorial, sample_article};
use crate::application::{AccessTokenVerifier, ArticleToolsService};
use crate::domain::Config;

struct FakeVerifier;

#[async_trait]
impl AccessTokenVerifier for FakeVerifier {
    async fn verify_access_token(&self, token: &str) -> Result<OAuthIdentity, OAuthError> {
        let (user, lifetime) = match token {
            "editor-token" => ("user_editor", 1),
            "reader-token" => ("user_reader", 1),
            "stale-token" => ("user_editor", -1),
            "outage-token" => return Err(OAuthError::Unavailable(anyhow::anyhow!("down"))),
            _ => return Err(OAuthError::InvalidAccessToken),
        };
        Ok(OAuthIdentity {
            clerk_user_id: user.to_string(),
            scopes: Vec::new(),
            expires_at: Some(Utc::now() + TimeDelta::hours(lifetime)),
        })
    }
}

struct FakeEditors;

#[async_trait]
impl EditorCheck for FakeEditors {
    async fn allowed(&self, viewer: &Viewer) -> bool {
        viewer.clerk_user_id() == Some("user_editor")
            && viewer.user_id() == deterministic_id("user_editor")
    }
}

fn app(editorial: Arc<FakeEditorial>) -> Router {
    let config = Config {
        resource_url: "https://api.example.com/mcp".to_string(),
        authorization_server: "https://clerk.example.com".to_string(),
        site_url: "https://www.example.com".to_string(),
    };
    let tools = ArticleToolsService::new(editorial, &config.site_url);
    routes(Arc::new(HttpHandler::new(
        config,
        tools,
        Arc::new(FakeVerifier),
        Arc::new(FakeEditors),
    )))
}

fn editorial() -> Arc<FakeEditorial> {
    Arc::new(FakeEditorial::holding(sample_article()))
}

fn post(token: &str, body: &str) -> Request<Body> {
    let mut request = Request::post("/mcp")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if !token.is_empty() {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    request.body(Body::from(body.to_string())).unwrap()
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, String, String) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let challenge = response
        .headers()
        .get("www-authenticate")
        .map(|value| value.to_str().unwrap().to_string())
        .unwrap_or_default();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap(), challenge)
}

async fn rpc(app: &Router, method: &str, params: Value) -> Value {
    let message = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let (status, body, _) = send(app, post("editor-token", &message.to_string())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap()
}

async fn call(app: &Router, name: &str, arguments: Value) -> Value {
    rpc(
        app,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
    .await["result"]
        .take()
}

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;

#[tokio::test]
async fn sign_in_problems_point_to_the_authorization_server() {
    let app = app(editorial());
    for (token, message) in [
        ("", "no bearer token\n"),
        ("forged-token", "invalid token: sign in to RealTalk again\n"),
        ("stale-token", "token expired\n"),
    ] {
        let (status, body, challenge) = send(&app, post(token, INITIALIZE)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, message);
        assert_eq!(
            challenge,
            "Bearer resource_metadata=\"https://api.example.com/.well-known/oauth-protected-resource/mcp\""
        );
    }
    let (status, body, challenge) = send(&app, post("outage-token", INITIALIZE)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body, "could not check this sign-in\n");
    assert!(challenge.is_empty());
}

#[tokio::test]
async fn protected_resource_metadata_is_public() {
    let app = app(editorial());
    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let (status, body, _) = send(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            "{\"resource\":\"https://api.example.com/mcp\",\"authorization_servers\":[\"https://clerk.example.com\"],\"bearer_methods_supported\":[\"header\"],\"resource_name\":\"RealTalk newsroom\"}\n"
        );
    }
}

#[tokio::test]
async fn signed_in_non_editors_are_refused() {
    let (status, body, _) = send(&app(editorial()), post("reader-token", INITIALIZE)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        "{\"error\":\"this account isn't a RealTalk editor\"}\n"
    );
}

#[tokio::test]
async fn transport_rules_match_stateless_streamable_http() {
    let app = app(editorial());
    let get = Request::get("/mcp")
        .header("authorization", "Bearer editor-token")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, get).await.0, StatusCode::METHOD_NOT_ALLOWED);
    let initialized = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let (status, body, _) = send(&app, post("editor-token", initialized)).await;
    assert_eq!((status, body.as_str()), (StatusCode::ACCEPTED, ""));
    let ping = r#"{"jsonrpc":"2.0","id":"a<b","method":"ping"}"#;
    let (_, body, _) = send(&app, post("editor-token", ping)).await;
    assert_eq!(body, r#"{"jsonrpc":"2.0","id":"a<b","result":{}}"#);
    let (status, body, _) = send(&app, post("editor-token", "[]")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, "malformed payload: empty batch\n");
}

#[tokio::test]
async fn the_tool_list_names_every_tool() {
    let listed = rpc(&app(editorial()), "tools/list", json!({})).await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "get_article",
            "get_writing_guide",
            "list_article_revisions",
            "list_articles",
            "restore_article_revision",
            "set_article_status",
            "update_article",
            "whoami"
        ]
    );
}

#[tokio::test]
async fn an_editor_edits_an_article() {
    let editorial = editorial();
    let id = editorial.article().id;
    let app = app(editorial.clone());
    let result = call(
        &app,
        "update_article",
        json!({
            "article": format!("https://www.example.com/news/old-headline-{id}"),
            "headline": "  Rates fall   again ",
        }),
    )
    .await;
    assert!(result.get("isError").is_none(), "{result}");
    let article = &result["structuredContent"]["article"];
    assert_eq!(article["headline"], "Rates fall again");
    assert_eq!(article["dek"], "Old dek");
    assert_eq!(article["body"].as_array().unwrap().len(), 1);
    assert_eq!(
        article["url"],
        format!("https://www.example.com/news/rates-fall-again-{id}")
    );
    assert!(
        result["structuredContent"]["note"]
            .as_str()
            .unwrap()
            .contains("readers see the new version now")
    );
    assert_eq!(
        *editorial.authors.lock().unwrap(),
        [EditAuthor {
            clerk_user_id: "user_editor".to_string(),
            via: EditChannel::Claude,
        }]
    );

    let invalid = call(
        &app,
        "update_article",
        json!({"article": id, "topic": "Weather"}),
    )
    .await;
    assert_eq!(invalid["isError"], true);
    assert!(
        invalid["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Pick a topic.")
    );

    let broken = call(
        &app,
        "restore_article_revision",
        json!({"article": id, "revision_id": uuid::Uuid::new_v4()}),
    )
    .await;
    assert_eq!(broken["isError"], true);
    assert_eq!(
        broken["content"][0]["text"],
        "something went wrong on the RealTalk server; try again"
    );
}

#[tokio::test]
async fn arguments_are_validated_like_the_go_sdk() {
    let app = app(editorial());
    for (name, arguments, message) in [
        (
            "get_article",
            json!({}),
            r#"validating root: required: missing properties: ["article"]"#,
        ),
        (
            "get_article",
            json!({"article": "x", "extra": 1}),
            r#"validating root: unexpected additional properties ["extra"]"#,
        ),
        (
            "list_articles",
            json!({"limit": "3"}),
            r#"validating root: validating /properties/limit: type: 3 has type "string", want "integer""#,
        ),
        (
            "update_article",
            json!({"article": "x", "body": [{"parts": []}]}),
            r#"validating root: validating /properties/body: validating /properties/body/items: required: missing properties: ["layout"]"#,
        ),
    ] {
        let result = call(&app, name, arguments).await;
        assert_eq!(result["isError"], true);
        assert_eq!(
            result["content"][0]["text"],
            format!("validating \"arguments\": {message}")
        );
    }
}

#[tokio::test]
async fn a_tool_subscription_stays_open_after_the_acknowledgement() {
    let message = r#"{"jsonrpc":"2.0","id":7,"method":"subscriptions/listen","params":{"notifications":{"toolsListChanged":true}}}"#;
    let response = app(editorial())
        .oneshot(post("editor-token", message))
        .await
        .unwrap();
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let mut stream = response.into_body().into_data_stream();
    let first = stream.next().await.unwrap().unwrap();
    assert!(first.starts_with(b"event: message\ndata: "));
    let next = tokio::time::timeout(std::time::Duration::from_millis(20), stream.next()).await;
    assert!(next.is_err());
}
