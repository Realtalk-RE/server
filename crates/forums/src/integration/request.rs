use axum::body::Body;
use chrono::TimeDelta;
use rt_core::web;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::domain::{Embed, NewPoll, NewPost, ProfileInput};

const MAX_REQUEST_BYTES: usize = 64 << 10;
const NANOSECONDS_PER_HOUR: i64 = 3_600_000_000_000;
const INVALID_JSON: &str = "invalid JSON request";
const ONE_OBJECT: &str = "request body must contain one JSON object";

pub(crate) enum Shape {
    Scalar,
    Strings,
    Named,
    Object(&'static [(&'static str, Shape)]),
}

pub(crate) trait Request: DeserializeOwned + Default {
    const SHAPE: Shape;
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ProfileRequest {
    handle: String,
    avatar_url: String,
    display_name: Option<String>,
    bio: Option<String>,
    location: Option<String>,
    instagram: Option<String>,
    linkedin: Option<String>,
    x: Option<String>,
    youtube: Option<String>,
    website: Option<String>,
}

impl Request for ProfileRequest {
    const SHAPE: Shape = Shape::Object(&[
        ("handle", Shape::Scalar),
        ("avatar_url", Shape::Scalar),
        ("display_name", Shape::Scalar),
        ("bio", Shape::Scalar),
        ("location", Shape::Scalar),
        ("instagram", Shape::Scalar),
        ("linkedin", Shape::Scalar),
        ("x", Shape::Scalar),
        ("youtube", Shape::Scalar),
        ("website", Shape::Scalar),
    ]);
}

impl From<ProfileRequest> for ProfileInput {
    fn from(request: ProfileRequest) -> Self {
        Self {
            handle: request.handle,
            avatar_url: request.avatar_url,
            display_name: request.display_name,
            bio: request.bio,
            location: request.location,
            instagram: request.instagram,
            linkedin: request.linkedin,
            x: request.x,
            youtube: request.youtube,
            website: request.website,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PollRequest {
    options: Vec<String>,
    duration_hours: i64,
}

const PROPERTY_SHAPE: Shape = Shape::Object(&[
    ("listing_id", Shape::Scalar),
    ("image", Shape::Scalar),
    ("image_alt", Shape::Scalar),
    ("near", Shape::Scalar),
    ("price", Shape::Scalar),
    ("original_price", Shape::Scalar),
    ("specs", Shape::Scalar),
    ("rent", Shape::Scalar),
    ("costs", Shape::Scalar),
    ("cash_flow", Shape::Scalar),
    ("caption", Shape::Scalar),
    ("date", Shape::Scalar),
]);

const BEFORE_AFTER_SHAPE: Shape =
    Shape::Object(&[("before", Shape::Scalar), ("after", Shape::Scalar)]);

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct CreatePostRequest {
    category: String,
    city_label: String,
    sentiment: String,
    body: String,
    embed: Option<Embed>,
    poll: Option<PollRequest>,
    thread: Vec<String>,
}

impl Request for CreatePostRequest {
    const SHAPE: Shape = Shape::Object(&[
        ("category", Shape::Scalar),
        ("city_label", Shape::Scalar),
        ("sentiment", Shape::Scalar),
        ("body", Shape::Scalar),
        (
            "embed",
            Shape::Object(&[
                ("kind", Shape::Scalar),
                ("property", PROPERTY_SHAPE),
                ("calculation", Shape::Named),
                ("before_after", BEFORE_AFTER_SHAPE),
            ]),
        ),
        (
            "poll",
            Shape::Object(&[
                ("options", Shape::Strings),
                ("duration_hours", Shape::Scalar),
            ]),
        ),
        ("thread", Shape::Strings),
    ]);
}

impl From<CreatePostRequest> for NewPost {
    fn from(request: CreatePostRequest) -> Self {
        Self {
            category: request.category,
            city_label: request.city_label,
            sentiment: request.sentiment,
            body: request.body,
            embed: request.embed,
            poll: request.poll.map(|poll| NewPoll {
                options: poll.options,
                duration: TimeDelta::nanoseconds(
                    poll.duration_hours.wrapping_mul(NANOSECONDS_PER_HOUR),
                ),
            }),
            thread: request.thread,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct EditPostRequest {
    pub(crate) body: String,
    pub(crate) sentiment: String,
}

impl Request for EditPostRequest {
    const SHAPE: Shape = Shape::Object(&[("body", Shape::Scalar), ("sentiment", Shape::Scalar)]);
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ReplyRequest {
    pub(crate) body: String,
}

impl Request for ReplyRequest {
    const SHAPE: Shape = Shape::Object(&[("body", Shape::Scalar)]);
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ReactionRequest {
    pub(crate) kind: String,
}

impl Request for ReactionRequest {
    const SHAPE: Shape = Shape::Object(&[("kind", Shape::Scalar)]);
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct VoteRequest {
    pub(crate) option_id: String,
}

impl Request for VoteRequest {
    const SHAPE: Shape = Shape::Object(&[("option_id", Shape::Scalar)]);
}

pub(crate) async fn decode<T: Request>(body: Body) -> Result<T, &'static str> {
    let bytes = web::read_body(body, MAX_REQUEST_BYTES)
        .await
        .map_err(|_| INVALID_JSON)?;
    parse(&String::from_utf8_lossy(&bytes))
}

fn parse<T: Request>(text: &str) -> Result<T, &'static str> {
    let mut stream = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    let value = stream.next().and_then(Result::ok).ok_or(INVALID_JSON)?;
    let decoded = match value {
        Value::Null => T::default(),
        value => {
            let shaped = normalize(value, &T::SHAPE).ok_or(INVALID_JSON)?;
            serde_json::from_value(shaped).map_err(|_| INVALID_JSON)?
        }
    };
    let rest = &text[stream.byte_offset()..];
    if !rest.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
        return Err(ONE_OBJECT);
    }
    Ok(decoded)
}

fn normalize(value: Value, shape: &Shape) -> Option<Value> {
    match (shape, value) {
        (Shape::Scalar, value) => Some(value),
        (Shape::Strings, Value::Array(items)) => Some(Value::Array(
            items
                .into_iter()
                .map(|item| match item {
                    Value::Null => Value::String(String::new()),
                    other => other,
                })
                .collect(),
        )),
        (Shape::Named, Value::Object(members)) => Some(Value::Object(
            members
                .into_iter()
                .filter(|(_, member)| !member.is_null())
                .collect(),
        )),
        (Shape::Object(fields), Value::Object(members)) => {
            let mut shaped = Map::new();
            for (key, member) in members {
                let (name, shape) = fields
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(&key))?;
                if !member.is_null() {
                    shaped.insert((*name).to_string(), normalize(member, shape)?);
                }
            }
            Some(Value::Object(shaped))
        }
        _ => None,
    }
}
