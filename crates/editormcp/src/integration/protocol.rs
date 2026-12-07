use serde_json::{Map, Value};

use super::tool_calls::{self, TOOLS_JSON};
use super::wire;
use crate::application::ArticleToolsService;
use crate::domain::SERVER_INSTRUCTIONS;

pub const NEW_PROTOCOL: &str = "2026-07-28";
pub const BATCHLESS_PROTOCOL: &str = "2025-06-18";
pub const DEFAULT_PROTOCOL: &str = "2025-03-26";
const LATEST_LEGACY_PROTOCOL: &str = "2025-11-25";
pub const SUPPORTED_PROTOCOLS: [&str; 5] = [
    NEW_PROTOCOL,
    LATEST_LEGACY_PROTOCOL,
    BATCHLESS_PROTOCOL,
    DEFAULT_PROTOCOL,
    "2024-11-05",
];
pub const META_PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";
const META_SUBSCRIPTION_ID: &str = "io.modelcontextprotocol/subscriptionId";

pub const PARSE_ERROR_CODE: i64 = 0;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_PROTOCOL: i64 = -32022;

const OPTIONAL_PARAMS: [&str; 9] = [
    "server/discover",
    "ping",
    "prompts/list",
    "tools/list",
    "resources/list",
    "resources/templates/list",
    "notifications/cancelled",
    "notifications/initialized",
    "notifications/roots/list_changed",
];
const REQUIRED_PARAMS: [&str; 10] = [
    "initialize",
    "completion/complete",
    "prompts/get",
    "tools/call",
    "resources/read",
    "logging/setLevel",
    "resources/subscribe",
    "subscriptions/listen",
    "resources/unsubscribe",
    "notifications/progress",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestId {
    Number(i64),
    Text(String),
}

impl RequestId {
    pub fn encode(&self) -> String {
        match self {
            Self::Number(number) => number.to_string(),
            Self::Text(text) => wire::plain(text),
        }
    }
}

#[derive(Debug)]
pub struct Message {
    pub id: Option<RequestId>,
    pub method: String,
    pub params: Option<Value>,
}

impl Message {
    pub fn is_request(&self) -> bool {
        !self.method.is_empty()
    }

    pub fn is_call(&self) -> bool {
        self.is_request() && self.id.is_some()
    }

    fn meta(&self) -> Option<&Map<String, Value>> {
        self.params.as_ref()?.get("_meta")?.as_object()
    }

    pub fn meta_version(&self) -> &str {
        self.meta()
            .and_then(|meta| meta.get(META_PROTOCOL_VERSION))
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    pub fn param_text(&self, name: &str) -> &str {
        self.params
            .as_ref()
            .and_then(|params| params.get(name))
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    pub fn check(&self) -> Result<(), (bool, String)> {
        let method = self.method.as_str();
        let optional = OPTIONAL_PARAMS.contains(&method);
        if !optional && !REQUIRED_PARAMS.contains(&method) {
            return Err((
                true,
                format!("JSON RPC not handled: {method:?} unsupported"),
            ));
        }
        let invalid = |reason: String| Err((false, format!("invalid request: {reason}")));
        let notification = method.starts_with("notifications/");
        if notification && self.id.is_some() {
            return invalid(format!("unexpected id for {method:?}"));
        }
        if !notification && self.id.is_none() {
            return invalid(format!("missing id for {method:?}"));
        }
        if !optional && self.params.is_none() {
            return invalid("missing required \"params\"".to_string());
        }
        Ok(())
    }
}

fn message(value: Value) -> Result<Message, String> {
    let Value::Object(mut members) = value else {
        return Err("unmarshaling jsonrpc message: not a JSON object".to_string());
    };
    let version = members
        .get("jsonrpc")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if version != "2.0" {
        return Err(format!(
            "invalid message version tag {version:?}; expected \"2.0\""
        ));
    }
    let id = match members.remove("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(RequestId::Text(text)),
        Some(Value::Number(number)) => {
            Some(RequestId::Number(number.as_i64().unwrap_or_else(|| {
                number.as_f64().unwrap_or_default() as i64
            })))
        }
        Some(other) => {
            let kind = match other {
                Value::Bool(_) => "bool",
                Value::Array(_) => "[]interface {}",
                _ => "map[string]interface {}",
            };
            return Err(format!("parse error: invalid ID type {kind}"));
        }
    };
    let method = match members.remove("method") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(method)) => method,
        Some(_) => return Err("unmarshaling jsonrpc message: invalid method".to_string()),
    };
    if method.is_empty() && id.is_none() {
        return Err("invalid request".to_string());
    }
    Ok(Message {
        id,
        method,
        params: members.remove("params"),
    })
}

pub fn read_batch(body: &[u8]) -> Result<(Vec<Message>, bool), String> {
    let value: Value = serde_json::from_slice(body).map_err(|error| {
        if error.is_eof() {
            "unmarshaling jsonrpc message: unexpected EOF".to_string()
        } else {
            format!("unmarshaling jsonrpc message: {error}")
        }
    })?;
    match value {
        Value::Array(items) if items.is_empty() => Err("empty batch".to_string()),
        Value::Array(items) => Ok((
            items.into_iter().map(message).collect::<Result<_, _>>()?,
            true,
        )),
        single => Ok((vec![message(single)?], false)),
    }
}

pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<String>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    fn with_data(mut self, data: String) -> Self {
        self.data = Some(data);
        self
    }

    fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("method not found: {method:?}"))
    }
}

pub fn response(id: Option<&RequestId>, result: Result<&str, &RpcError>) -> String {
    let mut fields = vec![("jsonrpc", wire::quoted("2.0"))];
    if let Some(id) = id {
        fields.push(("id", id.encode()));
    }
    match result {
        Ok(result) => fields.push(("result", result.to_string())),
        Err(error) => {
            let mut detail = vec![
                ("code", error.code.to_string()),
                ("message", wire::plain(&error.message)),
            ];
            if let Some(data) = &error.data {
                detail.push(("data", data.clone()));
            }
            fields.push(("error", wire::object(&detail)));
        }
    }
    wire::object(&fields)
}

fn server_info() -> String {
    wire::object(&[
        ("name", wire::quoted("realtalk-newsroom")),
        ("version", wire::quoted("1.0.0")),
    ])
}

fn server_meta() -> String {
    wire::object(&[(META_SERVER_INFO, server_info())])
}

fn capabilities() -> String {
    wire::object(&[
        ("logging", "{}".to_string()),
        (
            "tools",
            wire::object(&[("listChanged", "true".to_string())]),
        ),
    ])
}

fn listing(modern: bool, name: &str, items: &str) -> String {
    let mut fields = Vec::new();
    if modern {
        fields.push(("resultType", wire::quoted("complete")));
        fields.push(("_meta", server_meta()));
    }
    fields.push(("ttlMs", "0".to_string()));
    fields.push(("cacheScope", wire::quoted("public")));
    fields.push((name, items.to_string()));
    wire::object(&fields)
}

fn initialize(message: &Message) -> String {
    let requested = message.param_text("protocolVersion");
    let version = if requested != NEW_PROTOCOL && SUPPORTED_PROTOCOLS.contains(&requested) {
        requested
    } else {
        LATEST_LEGACY_PROTOCOL
    };
    wire::object(&[
        ("capabilities", capabilities()),
        ("instructions", wire::quoted(SERVER_INSTRUCTIONS)),
        ("protocolVersion", wire::quoted(version)),
        ("serverInfo", server_info()),
    ])
}

fn discover() -> String {
    wire::object(&[
        ("resultType", wire::quoted("complete")),
        ("_meta", server_meta()),
        ("ttlMs", "0".to_string()),
        ("cacheScope", wire::quoted("public")),
        (
            "supportedVersions",
            wire::array(
                SUPPORTED_PROTOCOLS
                    .iter()
                    .map(|version| wire::quoted(version)),
            ),
        ),
        ("capabilities", capabilities()),
        ("instructions", wire::quoted(SERVER_INSTRUCTIONS)),
    ])
}

pub fn check_modern(message: &Message) -> Result<(), RpcError> {
    let requested = message.meta_version();
    if !SUPPORTED_PROTOCOLS.contains(&requested) {
        let supported = wire::array(
            SUPPORTED_PROTOCOLS
                .iter()
                .map(|version| wire::quoted(version)),
        );
        return Err(
            RpcError::new(UNSUPPORTED_PROTOCOL, "unsupported protocol version").with_data(
                wire::object(&[
                    ("supported", supported),
                    ("requested", wire::plain(requested)),
                ]),
            ),
        );
    }
    let declares_capabilities = message
        .meta()
        .and_then(|meta| meta.get(META_CLIENT_CAPABILITIES))
        .is_some_and(Value::is_object);
    if !declares_capabilities {
        return Err(RpcError::new(
            INVALID_PARAMS,
            format!("missing or invalid _meta field {META_CLIENT_CAPABILITIES:?}"),
        ));
    }
    if matches!(
        message.method.as_str(),
        "ping" | "initialize" | "logging/setLevel"
    ) {
        return Err(RpcError::method_not_found(&message.method));
    }
    Ok(())
}

fn null_params(message: &Message) -> Result<(), RpcError> {
    if !matches!(message.params, Some(Value::Null)) {
        return Ok(());
    }
    let method = message.method.as_str();
    match method {
        "initialize" => Err(RpcError::new(
            PARSE_ERROR_CODE,
            format!("handling '{method}': missing required \"params\""),
        )),
        _ if REQUIRED_PARAMS.contains(&method) => Err(RpcError::new(
            INVALID_REQUEST,
            format!("handling '{method}': invalid request: missing required \"params\""),
        )),
        _ => Ok(()),
    }
}

async fn call_tool(
    tools: &ArticleToolsService,
    message: &Message,
    modern: bool,
    clerk_user_id: &str,
) -> Result<String, RpcError> {
    let name = message.param_text("name");
    let arguments = message
        .params
        .as_ref()
        .and_then(|params| params.get("arguments"));
    let outcome = tool_calls::call(tools, name, arguments, clerk_user_id)
        .await
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, format!("unknown tool {name:?}")))?;
    let mut fields = Vec::new();
    if modern {
        fields.push(("_meta", server_meta()));
    }
    fields.push(("content", outcome.content));
    if let Some(structured) = outcome.structured {
        fields.push(("structuredContent", structured));
    }
    if outcome.is_error {
        fields.push(("isError", "true".to_string()));
    }
    if modern {
        fields.push(("resultType", wire::quoted("complete")));
    }
    Ok(wire::object(&fields))
}

pub async fn dispatch(
    tools: &ArticleToolsService,
    message: &Message,
    modern: bool,
    clerk_user_id: &str,
) -> Result<String, RpcError> {
    null_params(message)?;
    let method = message.method.as_str();
    if matches!(
        method,
        "tools/list" | "resources/list" | "resources/templates/list" | "prompts/list"
    ) {
        if !message.param_text("cursor").is_empty() {
            return Err(RpcError::new(INVALID_PARAMS, "invalid params"));
        }
        let (name, items) = match method {
            "tools/list" => ("tools", TOOLS_JSON),
            "resources/list" => ("resources", "[]"),
            "prompts/list" => ("prompts", "[]"),
            _ => ("resourceTemplates", "[]"),
        };
        return Ok(listing(modern, name, items));
    }
    match method {
        "initialize" => Ok(initialize(message)),
        "ping" | "logging/setLevel" => Ok("{}".to_string()),
        "server/discover" if modern => Ok(discover()),
        "tools/call" => call_tool(tools, message, modern, clerk_user_id).await,
        "completion/complete"
            if !message
                .params
                .as_ref()
                .and_then(|params| params.get("ref"))
                .is_some_and(Value::is_object) =>
        {
            Err(RpcError::new(
                INVALID_PARAMS,
                "invalid params: missing required 'ref' field",
            ))
        }
        "prompts/get" => Err(RpcError::new(
            INVALID_PARAMS,
            format!("unknown prompt {:?}", message.param_text("name")),
        )),
        "resources/read" => Err(
            RpcError::new(INVALID_PARAMS, "Resource not found").with_data(wire::object(&[(
                "uri",
                wire::plain(message.param_text("uri")),
            )])),
        ),
        _ => Err(RpcError::method_not_found(method)),
    }
}

pub struct Subscription {
    pub events: String,
    pub stays_open: bool,
}

fn event(data: &str) -> String {
    format!("event: message\ndata: {data}\n\n")
}

pub fn error_event(id: Option<&RequestId>, error: &RpcError) -> String {
    event(&response(id, Err(error)))
}

pub fn subscribe(message: &Message, modern: bool) -> Result<Subscription, RpcError> {
    null_params(message)?;
    let requested = message
        .params
        .as_ref()
        .and_then(|params| params.get("notifications"))
        .filter(|notifications| !notifications.is_null());
    let (Some(requested), Some(id)) = (requested, message.id.as_ref()) else {
        return Err(RpcError::new(
            INVALID_PARAMS,
            "invalid params: missing required 'notifications' field",
        ));
    };
    let stays_open = requested.get("toolsListChanged") == Some(&Value::Bool(true));
    let allowed = if stays_open {
        wire::object(&[("toolsListChanged", "true".to_string())])
    } else {
        "{}".to_string()
    };
    let subscription = (META_SUBSCRIPTION_ID, id.encode());
    let params = wire::object(&[
        ("_meta", wire::object(std::slice::from_ref(&subscription))),
        ("notifications", allowed),
    ]);
    let mut events = event(&wire::object(&[
        ("jsonrpc", wire::quoted("2.0")),
        (
            "method",
            wire::quoted("notifications/subscriptions/acknowledged"),
        ),
        ("params", params),
    ]));
    if !stays_open {
        let result = if modern {
            wire::object(&[
                ("resultType", wire::quoted("complete")),
                (
                    "_meta",
                    wire::object(&[(META_SERVER_INFO, server_info()), subscription]),
                ),
            ])
        } else {
            wire::object(&[("_meta", wire::object(&[subscription]))])
        };
        events.push_str(&event(&response(Some(id), Ok(&result))));
    }
    Ok(Subscription { events, stays_open })
}
