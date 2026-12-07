use std::sync::LazyLock;

use rt_articles::{EditAuthor, EditChannel, Section};
use serde::Serialize;
use serde_json::{Value, json};

use super::schema::validate_arguments;
use super::wire;
use crate::application::{ArticleToolsService, ArticleUpdate};
use crate::domain::ToolError;

pub const TOOLS_JSON: &str = include_str!("../../data/tools_list.json");

static TOOLS: LazyLock<Vec<Value>> =
    LazyLock::new(|| serde_json::from_str(TOOLS_JSON).expect("embedded tool list"));

pub struct CallOutcome {
    pub content: String,
    pub structured: Option<String>,
    pub is_error: bool,
}

impl CallOutcome {
    fn failed(message: &str) -> Self {
        Self {
            content: text_content(message),
            structured: None,
            is_error: true,
        }
    }
}

fn text_content(text: &str) -> String {
    wire::array([wire::object(&[
        ("type", wire::quoted("text")),
        ("text", wire::quoted(text)),
    ])])
}

fn input_schema(name: &str) -> Option<&'static Value> {
    TOOLS
        .iter()
        .find(|tool| tool["name"] == name)
        .map(|tool| &tool["inputSchema"])
}

fn parse_arguments(raw: Option<&Value>) -> Result<Value, String> {
    match raw {
        None | Some(Value::Null) => Ok(json!({})),
        Some(object @ Value::Object(_)) => Ok(object.clone()),
        Some(other) => Err(format!(
            "validating \"arguments\": unmarshaling arguments: json: cannot unmarshal {:?} into Go value of type map[string]interface {{}}",
            other.to_string()
        )),
    }
}

fn text(arguments: &Value, name: &str) -> String {
    arguments[name].as_str().unwrap_or_default().to_string()
}

fn optional_text(arguments: &Value, name: &str) -> Option<String> {
    arguments[name].as_str().map(str::to_string)
}

fn limit(arguments: &Value) -> i64 {
    arguments["limit"]
        .as_i64()
        .or_else(|| arguments["limit"].as_f64().map(|float| float as i64))
        .unwrap_or_default()
}

fn update(arguments: &Value) -> Result<ArticleUpdate, ToolError> {
    let body = serde_json::from_value::<Option<Vec<Section>>>(arguments["body"].clone())
        .map_err(|error| ToolError::Editorial(anyhow::Error::from(error).into()))?;
    Ok(ArticleUpdate {
        article: text(arguments, "article"),
        topic: optional_text(arguments, "topic"),
        headline: optional_text(arguments, "headline"),
        dek: optional_text(arguments, "dek"),
        body,
    })
}

fn encode<T: Serialize>(output: Result<T, ToolError>) -> Result<Value, ToolError> {
    serde_json::to_value(output?)
        .map_err(|error| ToolError::Editorial(anyhow::Error::from(error).into()))
}

async fn run(
    tools: &ArticleToolsService,
    name: &str,
    arguments: &Value,
    clerk_user_id: &str,
) -> Result<Value, ToolError> {
    let author = EditAuthor {
        clerk_user_id: clerk_user_id.to_string(),
        via: EditChannel::Claude,
    };
    let article = text(arguments, "article");
    match name {
        "whoami" => Ok(json!({ "clerk_user_id": clerk_user_id, "editor": true })),
        "get_writing_guide" => encode(Ok(tools.guide())),
        "list_articles" => encode(
            tools
                .list(&text(arguments, "status"), limit(arguments))
                .await,
        ),
        "get_article" => encode(tools.get(&article).await),
        "update_article" => encode(tools.update(update(arguments)?, &author).await),
        "set_article_status" => {
            encode(tools.set_status(&article, &text(arguments, "status")).await)
        }
        "list_article_revisions" => encode(tools.revisions(&article, limit(arguments)).await),
        "restore_article_revision" => encode(
            tools
                .restore(&article, &text(arguments, "revision_id"), &author)
                .await,
        ),
        _ => Err(ToolError::Editorial(
            anyhow::anyhow!("unknown tool {name:?}").into(),
        )),
    }
}

pub async fn call(
    tools: &ArticleToolsService,
    name: &str,
    raw_arguments: Option<&Value>,
    clerk_user_id: &str,
) -> Option<CallOutcome> {
    let schema = input_schema(name)?;
    let arguments = match parse_arguments(raw_arguments) {
        Ok(arguments) => arguments,
        Err(message) => return Some(CallOutcome::failed(&message)),
    };
    if let Err(message) = validate_arguments(schema, &arguments) {
        return Some(CallOutcome::failed(&message));
    }
    Some(match run(tools, name, &arguments, clerk_user_id).await {
        Ok(output) => {
            let encoded = wire::sorted(&output);
            CallOutcome {
                content: text_content(&encoded),
                structured: Some(encoded),
                is_error: false,
            }
        }
        Err(error) => {
            let shown = error.user_message();
            if shown != error.to_string() {
                tracing::error!(tool = name, %error, "MCP tool failed");
            }
            CallOutcome::failed(&shown)
        }
    })
}
