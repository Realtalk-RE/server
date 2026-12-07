use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, any};
use chrono::Utc;
use futures::StreamExt;
use rt_articles::{EditorCheck, GoUrl};
use rt_auth::OAuthError;
use rt_core::accounts::{Identity, Viewer, deterministic_id};
use rt_core::web;
use serde::Serialize;
use serde_json::json;

use super::protocol::{
    self, BATCHLESS_PROTOCOL, DEFAULT_PROTOCOL, HEADER_MISMATCH, INVALID_PARAMS,
    META_PROTOCOL_VERSION, METHOD_NOT_FOUND, Message, NEW_PROTOCOL, RpcError, SUPPORTED_PROTOCOLS,
    Subscription,
};
use super::wire;
use crate::application::{AccessTokenVerifier, ArticleToolsService};
use crate::domain::{Config, resource_metadata_url};

const MAX_REQUEST_BYTES: usize = 4 << 20;
const PROTOCOL_HEADER: &str = "mcp-protocol-version";
const METHOD_HEADER: &str = "mcp-method";
const NAME_HEADER: &str = "mcp-name";
const CACHE_CONTROL: &str = "no-cache, no-transform";
const WELL_KNOWN: &str = "/.well-known/oauth-protected-resource";

pub struct HttpHandler {
    config: Config,
    tools: ArticleToolsService,
    verifier: Arc<dyn AccessTokenVerifier>,
    editors: Arc<dyn EditorCheck>,
}

impl HttpHandler {
    pub fn new(
        config: Config,
        tools: ArticleToolsService,
        verifier: Arc<dyn AccessTokenVerifier>,
        editors: Arc<dyn EditorCheck>,
    ) -> Self {
        Self {
            config,
            tools,
            verifier,
            editors,
        }
    }
}

fn url_path(url: &str) -> String {
    GoUrl::parse(url)
        .map(|parsed| parsed.path_string())
        .unwrap_or_default()
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    let mut mounted: BTreeMap<String, MethodRouter<Arc<HttpHandler>>> = BTreeMap::new();
    mounted.insert(WELL_KNOWN.to_string(), any(protected_resource));
    mounted.insert(
        url_path(&resource_metadata_url(&handler.config.resource_url)),
        any(protected_resource),
    );
    mounted.insert(url_path(&handler.config.resource_url), any(serve_mcp));
    mounted
        .into_iter()
        .filter(|(path, _)| path.starts_with('/'))
        .fold(Router::new(), |router, (path, route)| {
            router.route(&path, route)
        })
        .with_state(handler)
}

#[derive(Serialize)]
struct ProtectedResourceMetadata<'a> {
    resource: &'a str,
    authorization_servers: [&'a str; 1],
    bearer_methods_supported: [&'static str; 1],
    resource_name: &'static str,
}

async fn protected_resource(State(handler): State<Arc<HttpHandler>>, method: Method) -> Response {
    let mut response = if method == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else if method != Method::GET {
        web::text_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed")
    } else {
        web::json(
            StatusCode::OK,
            &ProtectedResourceMetadata {
                resource: &handler.config.resource_url,
                authorization_servers: [&handler.config.authorization_server],
                bearer_methods_supported: ["header"],
                resource_name: "RealTalk newsroom",
            },
        )
    };
    for (name, value) in [
        (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
        (header::ACCESS_CONTROL_ALLOW_METHODS, "GET, OPTIONS"),
        (header::ACCESS_CONTROL_ALLOW_HEADERS, "Content-Type"),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

impl HttpHandler {
    fn challenge(&self, status: StatusCode, message: &str) -> Response {
        let mut response = web::text_error(status, message);
        let metadata = resource_metadata_url(&self.config.resource_url);
        if status == StatusCode::UNAUTHORIZED
            && !metadata.is_empty()
            && let Ok(value) =
                HeaderValue::from_str(&format!("Bearer resource_metadata={metadata:?}"))
        {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, value);
        }
        response
    }

    async fn authenticate(&self, headers: &HeaderMap) -> Result<String, Response> {
        let fields: Vec<&str> = header_text(headers, "authorization")
            .split_whitespace()
            .collect();
        let token = match fields.as_slice() {
            [scheme, token] if scheme.eq_ignore_ascii_case("bearer") => *token,
            _ => return Err(self.challenge(StatusCode::UNAUTHORIZED, "no bearer token")),
        };
        let identity = match self.verifier.verify_access_token(token).await {
            Ok(identity) => identity,
            Err(OAuthError::InvalidAccessToken) => {
                return Err(self.challenge(
                    StatusCode::UNAUTHORIZED,
                    "invalid token: sign in to RealTalk again",
                ));
            }
            Err(OAuthError::Unavailable(error)) => {
                tracing::error!(error = %format!("{error:#}"), "Verify MCP access token");
                return Err(self.challenge(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "could not check this sign-in",
                ));
            }
        };
        if identity
            .expires_at
            .is_some_and(|expires| expires < Utc::now())
        {
            return Err(self.challenge(StatusCode::UNAUTHORIZED, "token expired"));
        }
        let viewer = Viewer(
            deterministic_id(&identity.clerk_user_id).map(|user_id| Identity {
                user_id,
                clerk_user_id: identity.clerk_user_id.clone(),
            }),
        );
        if identity.clerk_user_id.is_empty() || !self.editors.allowed(&viewer).await {
            return Err(web::json(
                StatusCode::FORBIDDEN,
                &json!({ "error": "this account isn't a RealTalk editor" }),
            ));
        }
        Ok(identity.clerk_user_id)
    }
}

fn accepts_both(headers: &HeaderMap) -> bool {
    let mut json_ok = false;
    let mut stream_ok = false;
    for value in headers.get_all(header::ACCEPT) {
        for entry in value.to_str().unwrap_or_default().split(',') {
            let media = entry.split(';').next().unwrap_or_default().trim();
            match media.to_ascii_lowercase().as_str() {
                "application/json" | "application/*" => json_ok = true,
                "text/event-stream" | "text/*" => stream_ok = true,
                "*/*" => {
                    json_ok = true;
                    stream_ok = true;
                }
                _ => {}
            }
        }
    }
    json_ok && stream_ok
}

fn bad_request(message: &str) -> Response {
    web::text_error(StatusCode::BAD_REQUEST, message)
}

fn check_transport(method: &Method, headers: &HeaderMap) -> Result<(), Response> {
    let version = header_text(headers, PROTOCOL_HEADER);
    if !version.is_empty() && !SUPPORTED_PROTOCOLS.contains(&version) && version < NEW_PROTOCOL {
        return Err(bad_request(&format!(
            "Bad Request: Unsupported protocol version (supported versions: {})",
            SUPPORTED_PROTOCOLS.join(",")
        )));
    }
    if method != Method::POST {
        let mut response = web::text_error(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        return Err(response);
    }
    let content_type = header_text(headers, "content-type")
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    if !content_type.eq_ignore_ascii_case("application/json") {
        return Err(web::text_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type must be 'application/json'",
        ));
    }
    if !accepts_both(headers) {
        return Err(bad_request(
            "Accept must contain both 'application/json' and 'text/event-stream'",
        ));
    }
    Ok(())
}

fn json_response(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

fn rejection(status: StatusCode, message: &Message, error: &RpcError) -> Response {
    json_response(status, protocol::response(message.id.as_ref(), Err(error)))
}

fn check_message(message: &Message, version: &str) -> Result<(), Response> {
    if let Err((not_handled, reason)) = message.check() {
        if not_handled && message.is_call() && version >= NEW_PROTOCOL {
            let error = RpcError::new(METHOD_NOT_FOUND, reason);
            return Err(rejection(StatusCode::NOT_FOUND, message, &error));
        }
        return Err(bad_request(&reason));
    }
    Ok(())
}

fn check_versions(message: &Message, header_version: &str) -> Result<(), Response> {
    let version = if header_version.is_empty() {
        DEFAULT_PROTOCOL
    } else {
        header_version
    };
    let meta_version = message.meta_version();
    if !(message.is_call() && version >= NEW_PROTOCOL) && meta_version.is_empty() {
        return Ok(());
    }
    let error = if header_version.is_empty() {
        RpcError::new(
            HEADER_MISMATCH,
            format!(
                "Mcp-Protocol-Version header is required for requests carrying {META_PROTOCOL_VERSION:?}"
            ),
        )
    } else if meta_version.is_empty() {
        RpcError::new(
            INVALID_PARAMS,
            format!("missing or invalid _meta field {META_PROTOCOL_VERSION:?}"),
        )
    } else if header_version != meta_version {
        RpcError::new(
            HEADER_MISMATCH,
            format!(
                "Mcp-Protocol-Version header {header_version:?} does not match request {META_PROTOCOL_VERSION} {meta_version:?}"
            ),
        )
    } else {
        return Ok(());
    };
    Err(rejection(StatusCode::BAD_REQUEST, message, &error))
}

fn standard_header_error(headers: &HeaderMap, message: &Message) -> Option<String> {
    if header_text(headers, PROTOCOL_HEADER) < NEW_PROTOCOL || !message.is_request() {
        return None;
    }
    let method = header_text(headers, METHOD_HEADER);
    if method.is_empty() {
        return Some("missing required Mcp-Method header".to_string());
    }
    if method != message.method {
        return Some(format!(
            "header mismatch: Mcp-Method header value '{method}' does not match body value '{}'",
            message.method
        ));
    }
    let expected = match message.method.as_str() {
        "tools/call" | "prompts/get" => message.param_text("name"),
        "resources/read" => message.param_text("uri"),
        _ => return None,
    };
    let name = header_text(headers, NAME_HEADER);
    if name.is_empty() {
        return Some(format!(
            "missing required Mcp-Name header for method {:?}",
            message.method
        ));
    }
    (name != expected).then(|| {
        format!(
            "header mismatch: Mcp-Name header value '{name}' does not match body value '{expected}'"
        )
    })
}

fn cacheable(status: StatusCode, content_type: &'static str, body: Body) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, CACHE_CONTROL),
        ],
        body,
    )
        .into_response()
}

fn event_stream(subscription: Subscription) -> Response {
    let body = if subscription.stays_open {
        let first = Bytes::from(subscription.events);
        Body::from_stream(
            futures::stream::once(async move { Ok::<_, Infallible>(first) })
                .chain(futures::stream::pending()),
        )
    } else {
        Body::from(subscription.events)
    };
    let mut response = cacheable(StatusCode::OK, "text/event-stream", body);
    response
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    response
}

impl HttpHandler {
    async fn serve_post(
        &self,
        headers: &HeaderMap,
        body: Body,
        clerk_user_id: &str,
    ) -> Result<Response, Response> {
        let body = web::read_body(body, MAX_REQUEST_BYTES)
            .await
            .map_err(|error| match error {
                web::BodyError::TooLarge => web::text_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    &format!("request body exceeds {MAX_REQUEST_BYTES} bytes"),
                ),
                web::BodyError::Invalid(_) => bad_request("failed to read body"),
            })?;
        if headers.contains_key("last-event-id") {
            return Err(bad_request("can't send Last-Event-ID for POST request"));
        }
        if body.is_empty() {
            return Err(bad_request("POST requires a non-empty body"));
        }
        let (messages, is_batch) = protocol::read_batch(&body)
            .map_err(|error| bad_request(&format!("malformed payload: {error}")))?;
        let header_version = header_text(headers, PROTOCOL_HEADER);
        let version = if header_version.is_empty() {
            DEFAULT_PROTOCOL
        } else {
            header_version
        };
        if is_batch && version >= BATCHLESS_PROTOCOL {
            return Err(bad_request(&format!(
                "JSON-RPC batching is not supported in {BATCHLESS_PROTOCOL} and later (request version: {version})"
            )));
        }
        for message in messages.iter().filter(|message| message.is_request()) {
            check_message(message, version)?;
            check_versions(message, header_version)?;
        }
        if let [message] = messages.as_slice()
            && !is_batch
            && let Some(reason) = standard_header_error(headers, message)
        {
            let error = RpcError::new(HEADER_MISMATCH, reason);
            return Err(rejection(StatusCode::BAD_REQUEST, message, &error));
        }
        if let [message] = messages.as_slice()
            && message.is_call()
            && message.method == "subscriptions/listen"
        {
            return Ok(listen(message));
        }
        Ok(self.answer(&messages, is_batch, clerk_user_id).await)
    }

    async fn answer(&self, messages: &[Message], is_batch: bool, clerk_user_id: &str) -> Response {
        let calls: Vec<&Message> = messages
            .iter()
            .filter(|message| message.is_call())
            .collect();
        if calls.is_empty() {
            return StatusCode::ACCEPTED.into_response();
        }
        let mut status = StatusCode::OK;
        let mut replies = Vec::with_capacity(calls.len());
        for message in calls {
            let modern = !message.meta_version().is_empty();
            let precondition = if modern {
                protocol::check_modern(message)
            } else {
                Ok(())
            };
            let result = match precondition {
                Ok(()) => protocol::dispatch(&self.tools, message, modern, clerk_user_id).await,
                Err(error) => Err(error),
            };
            if modern && let Err(error) = &result {
                status = error_status(error);
            }
            replies.push(protocol::response(
                message.id.as_ref(),
                result.as_ref().map(String::as_str),
            ));
        }
        let body = if is_batch {
            wire::array(replies)
        } else {
            replies.concat()
        };
        cacheable(status, "application/json", Body::from(body))
    }
}

fn error_status(error: &RpcError) -> StatusCode {
    if error.code == METHOD_NOT_FOUND {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::BAD_REQUEST
    }
}

fn listen(message: &Message) -> Response {
    let modern = !message.meta_version().is_empty();
    let precondition = if modern {
        protocol::check_modern(message)
    } else {
        Ok(())
    };
    match precondition.and_then(|()| protocol::subscribe(message, modern)) {
        Ok(subscription) => event_stream(subscription),
        Err(error) if modern => {
            let body = protocol::response(message.id.as_ref(), Err(&error));
            cacheable(error_status(&error), "application/json", Body::from(body))
        }
        Err(error) => event_stream(Subscription {
            events: protocol::error_event(message.id.as_ref(), &error),
            stays_open: false,
        }),
    }
}

async fn serve_mcp(State(handler): State<Arc<HttpHandler>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let clerk_user_id = match handler.authenticate(&parts.headers).await {
        Ok(clerk_user_id) => clerk_user_id,
        Err(response) => return response,
    };
    if let Err(response) = check_transport(&parts.method, &parts.headers) {
        return response;
    }
    handler
        .serve_post(&parts.headers, body, &clerk_user_id)
        .await
        .unwrap_or_else(|response| response)
}

#[cfg(test)]
mod tests;
