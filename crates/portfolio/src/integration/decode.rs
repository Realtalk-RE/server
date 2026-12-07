use std::fmt;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, header};
use rt_core::web::{self, BodyError};
use serde::Serialize;
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

const MAX_REQUEST_BYTES: usize = 8 << 10;
const NOT_VALID: &str = "request body is not valid JSON";

#[derive(Debug, Default, Serialize)]
pub struct InputView {
    pub name: String,
    pub address: String,
    pub city: String,
    pub market: String,
    #[serde(rename = "type")]
    pub property_type: String,
    pub units: i64,
    pub purchase_price: i64,
    pub current_value: i64,
    pub loan_balance: i64,
    pub monthly_rent: i64,
    pub monthly_mortgage: i64,
    pub monthly_expenses: i64,
    pub purchased_on: String,
}

enum Slot<'a> {
    Text(&'a mut String),
    Number(&'a mut i64),
}

impl InputView {
    fn slot(&mut self, key: &str) -> Option<(&'static str, Slot<'_>)> {
        let folded: String = key
            .chars()
            .map(|character| match character {
                '\u{17f}' => 's',
                '\u{212a}' => 'k',
                other => other.to_ascii_lowercase(),
            })
            .collect();
        Some(match folded.as_str() {
            "name" => ("name", Slot::Text(&mut self.name)),
            "address" => ("address", Slot::Text(&mut self.address)),
            "city" => ("city", Slot::Text(&mut self.city)),
            "market" => ("market", Slot::Text(&mut self.market)),
            "type" => ("type", Slot::Text(&mut self.property_type)),
            "units" => ("units", Slot::Number(&mut self.units)),
            "purchase_price" => ("purchase_price", Slot::Number(&mut self.purchase_price)),
            "current_value" => ("current_value", Slot::Number(&mut self.current_value)),
            "loan_balance" => ("loan_balance", Slot::Number(&mut self.loan_balance)),
            "monthly_rent" => ("monthly_rent", Slot::Number(&mut self.monthly_rent)),
            "monthly_mortgage" => ("monthly_mortgage", Slot::Number(&mut self.monthly_mortgage)),
            "monthly_expenses" => ("monthly_expenses", Slot::Number(&mut self.monthly_expenses)),
            "purchased_on" => ("purchased_on", Slot::Text(&mut self.purchased_on)),
            _ => return None,
        })
    }

    fn assign(&mut self, key: &str, raw: &RawValue) -> Result<(), String> {
        let Some((field, slot)) = self.slot(key) else {
            let quoted = format!("{key:?}");
            return Err(format!("unknown field {}", quoted.trim_matches('"')));
        };
        let literal = raw.get();
        if literal == "null" {
            return Ok(());
        }
        match slot {
            Slot::Text(target) if literal.starts_with('"') => {
                *target = serde_json::from_str(literal).map_err(|_| NOT_VALID.to_string())?;
            }
            Slot::Text(_) => return Err(format!("{field} must be a string")),
            Slot::Number(target) => {
                *target = literal
                    .parse()
                    .map_err(|_| format!("{field} must be a whole number"))?;
            }
        }
        Ok(())
    }
}

struct Members(Vec<(String, Box<RawValue>)>);

struct MembersVisitor;

impl<'de> Visitor<'de> for MembersVisitor {
    type Value = Members;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members, A::Error> {
        let mut members = Vec::new();
        while let Some(member) = map.next_entry()? {
            members.push(member);
        }
        Ok(Members(members))
    }
}

fn parse(body: &[u8]) -> Result<InputView, String> {
    let mut stream = serde_json::Deserializer::from_slice(body).into_iter::<Box<RawValue>>();
    let value = match stream.next() {
        None => return Err("request body is empty".to_string()),
        Some(Err(_)) => return Err(NOT_VALID.to_string()),
        Some(Ok(value)) => value,
    };
    let mut view = InputView::default();
    let literal = value.get();
    if literal.starts_with('{') {
        let Members(members) = serde_json::Deserializer::from_str(literal)
            .deserialize_map(MembersVisitor)
            .map_err(|_| NOT_VALID.to_string())?;
        let mut first_error = None;
        for (key, raw) in members {
            if let Err(message) = view.assign(&key, &raw) {
                first_error.get_or_insert(message);
            }
        }
        if let Some(message) = first_error {
            return Err(message);
        }
    } else if literal != "null" {
        return Err("request body must be a JSON object".to_string());
    }
    let rest = &body[stream.byte_offset()..];
    if !rest.iter().all(|byte| b" \t\r\n".contains(byte)) {
        return Err("request body must contain one JSON object".to_string());
    }
    Ok(view)
}

fn is_token(value: &str) -> bool {
    !value.is_empty() && value.chars().all(is_token_char)
}

fn is_token_char(character: char) -> bool {
    character.is_ascii_graphic() && !"()<>@,;:\\\"/[]?=".contains(character)
}

fn split_token(value: &str) -> Option<(&str, &str)> {
    let end = value
        .find(|character| !is_token_char(character))
        .unwrap_or(value.len());
    (end > 0).then(|| value.split_at(end))
}

fn split_value(value: &str) -> Option<(String, &str)> {
    let Some(quoted) = value.strip_prefix('"') else {
        return split_token(value).map(|(token, rest)| (token.to_string(), rest));
    };
    let mut text = String::new();
    let mut characters = quoted.char_indices();
    while let Some((index, character)) = characters.next() {
        match character {
            '"' => return Some((text, &quoted[index + 1..])),
            '\\' => text.push(characters.next()?.1),
            '\r' | '\n' => return None,
            other => text.push(other),
        }
    }
    None
}

fn is_json_content_type(header: &str) -> bool {
    let (media_type, mut rest) = header.split_at(header.find(';').unwrap_or(header.len()));
    let media_type = media_type.trim().to_ascii_lowercase();
    if media_type != "application/json" || !media_type.split('/').all(is_token) {
        return false;
    }
    let mut parameters: Vec<(String, String)> = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() || rest.trim_end() == ";" {
            return true;
        }
        let parameter = rest
            .strip_prefix(';')
            .and_then(|rest| split_token(rest.trim_start()))
            .and_then(|(name, rest)| {
                let rest = rest.trim_start().strip_prefix('=')?;
                let (value, rest) = split_value(rest.trim_start())?;
                Some((name.to_ascii_lowercase(), value, rest))
            });
        let Some((name, value, remaining)) = parameter else {
            return false;
        };
        if parameters
            .iter()
            .any(|(seen, earlier)| *seen == name && *earlier != value)
        {
            return false;
        }
        parameters.push((name, value));
        rest = remaining;
    }
}

pub async fn read_input(
    headers: &HeaderMap,
    body: Body,
) -> Result<InputView, (StatusCode, String)> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !is_json_content_type(content_type) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content type must be application/json".to_string(),
        ));
    }
    let body = web::read_body(body, MAX_REQUEST_BYTES)
        .await
        .map_err(|error| match error {
            BodyError::TooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "request body is too large".to_string(),
            ),
            BodyError::Invalid(_) => (StatusCode::BAD_REQUEST, NOT_VALID.to_string()),
        })?;
    parse(&body).map_err(|message| (StatusCode::BAD_REQUEST, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_follow_go_media_type_parsing() {
        for accepted in [
            "application/json",
            "Application/JSON ; charset=utf-8",
            "application/json;",
            "application/json; charset=\"utf-8\"",
        ] {
            assert!(is_json_content_type(accepted), "{accepted}");
        }
        for rejected in [
            "",
            "text/plain",
            "application/json; charset",
            "application/json; a=1; a=2",
            "application/json x",
        ] {
            assert!(!is_json_content_type(rejected), "{rejected}");
        }
    }

    #[test]
    fn decoding_follows_go_rules() {
        let view = parse(br#"{"NAME":"a","name":null,"units":2}"#).unwrap();
        assert_eq!((view.name.as_str(), view.units), ("a", 2));
        assert!(parse(b"null").is_ok());
        for (body, message) in [
            ("  ", "request body is empty"),
            ("{\"name\":", NOT_VALID),
            ("[1]", "request body must be a JSON object"),
            ("{\"units\":1e3}", "units must be a whole number"),
            ("{\"name\":5}", "name must be a string"),
            ("{\"x\":1,\"units\":\"a\"}", "unknown field x"),
            ("{} {", "request body must contain one JSON object"),
        ] {
            assert_eq!(parse(body.as_bytes()).unwrap_err(), message, "{body}");
        }
    }
}
