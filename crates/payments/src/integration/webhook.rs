use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Map, Value};
use sha2::Sha256;

use crate::integration::stripe::STRIPE_API_VERSION;

const TOLERANCE_NANOS: i128 = 300 * 1_000_000_000;
const SIGNING_VERSION: &str = "v1";
const ZERO_TIME_UNIX: i64 = -62_135_596_800;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub(crate) enum WebhookError {
    #[error("webhook has invalid Stripe-Signature header")]
    InvalidHeader,
    #[error("webhook had no valid signature")]
    NoValidSignature,
    #[error("webhook has no Stripe-Signature header")]
    NotSigned,
    #[error("timestamp wasn't within tolerance")]
    TooOld,
    #[error("Failed to parse webhook body json: {0}")]
    Body(String),
    #[error("Did you use ConstructEvent to parse an EventNotification?")]
    NotAnEvent,
    #[error("Received event with API version {0}, but the server expects {STRIPE_API_VERSION}")]
    ApiVersion(String),
}

#[derive(Debug)]
pub(crate) struct Event {
    pub kind: String,
    pub created: i64,
    pub object: Option<Vec<u8>>,
}

struct SignedHeader {
    timestamp: Option<i64>,
    signatures: Vec<Vec<u8>>,
}

fn parse_signature_header(header: &str) -> Result<SignedHeader, WebhookError> {
    if header.is_empty() {
        return Err(WebhookError::NotSigned);
    }
    let mut signed = SignedHeader {
        timestamp: None,
        signatures: Vec::new(),
    };
    for pair in header.split(',') {
        let parts: Vec<&str> = pair.split('=').collect();
        let [name, value] = parts[..] else {
            return Err(WebhookError::InvalidHeader);
        };
        match name {
            "t" => {
                signed.timestamp = Some(value.parse().map_err(|_| WebhookError::InvalidHeader)?);
            }
            SIGNING_VERSION => {
                if let Ok(signature) = hex::decode(value) {
                    signed.signatures.push(signature);
                }
            }
            _ => {}
        }
    }
    if signed.signatures.is_empty() {
        return Err(WebhookError::NoValidSignature);
    }
    Ok(signed)
}

pub(crate) fn signature_mac(timestamp: i64, payload: &[u8], secret: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .expect("HMAC accepts a key of any length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(payload);
    mac
}

fn verify_signature(
    payload: &[u8],
    header: &str,
    secret: &str,
    now: DateTime<Utc>,
) -> Result<(), WebhookError> {
    let signed = parse_signature_header(header)?;
    let timestamp = signed.timestamp.unwrap_or(ZERO_TIME_UNIX);
    let now_nanos =
        i128::from(now.timestamp()) * 1_000_000_000 + i128::from(now.timestamp_subsec_nanos());
    if now_nanos - i128::from(timestamp) * 1_000_000_000 > TOLERANCE_NANOS {
        return Err(WebhookError::TooOld);
    }
    let matches = signed.signatures.iter().any(|signature| {
        signature_mac(timestamp, payload, secret)
            .verify_slice(signature)
            .is_ok()
    });
    matches.then_some(()).ok_or(WebhookError::NoValidSignature)
}

fn body_error(message: &str) -> WebhookError {
    WebhookError::Body(message.to_string())
}

fn string_field(fields: &Map<String, Value>, name: &str) -> Result<String, WebhookError> {
    match fields.get(name) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.clone()),
        Some(_) => Err(body_error(&format!("{name} must be a string"))),
    }
}

fn integer_field(fields: &Map<String, Value>, name: &str) -> Result<i64, WebhookError> {
    match fields.get(name) {
        None | Some(Value::Null) => Ok(0),
        Some(value) => value
            .as_i64()
            .ok_or_else(|| body_error(&format!("{name} must be an integer"))),
    }
}

fn object_or_null(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Object(_) | Value::Null))
}

fn data_object(fields: &Map<String, Value>) -> Result<Option<Vec<u8>>, WebhookError> {
    match fields.get("data") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(data)) => {
            let previous = data.get("previous_attributes");
            let object = data.get("object");
            if (previous.is_some() && !object_or_null(previous)) || !object_or_null(object) {
                return Err(body_error("data.object must be an object"));
            }
            serde_json::to_vec(&object)
                .map(Some)
                .map_err(|error| WebhookError::Body(error.to_string()))
        }
        Some(_) => Err(body_error("data must be an object")),
    }
}

pub(crate) fn construct_event(
    payload: &[u8],
    header: &str,
    secret: &str,
    now: DateTime<Utc>,
) -> Result<Event, WebhookError> {
    verify_signature(payload, header, secret, now)?;
    let value: Value =
        serde_json::from_slice(payload).map_err(|error| WebhookError::Body(error.to_string()))?;
    let fields = match &value {
        Value::Object(fields) => fields,
        Value::Null => return Err(WebhookError::NotAnEvent),
        _ => return Err(body_error("event must be an object")),
    };
    if string_field(fields, "object")? != "event" {
        return Err(WebhookError::NotAnEvent);
    }
    let api_version = string_field(fields, "api_version")?;
    let event = Event {
        kind: string_field(fields, "type")?,
        created: integer_field(fields, "created")?,
        object: data_object(fields)?,
    };
    if !is_compatible_api_version(&api_version) {
        return Err(WebhookError::ApiVersion(api_version));
    }
    Ok(event)
}

fn release_train(version: &str) -> Option<&str> {
    version.split('.').nth(1)
}

fn is_compatible_api_version(event_version: &str) -> bool {
    match (
        release_train(STRIPE_API_VERSION),
        release_train(event_version),
    ) {
        (Some("preview"), _) => STRIPE_API_VERSION == event_version,
        (Some(ours), Some(theirs)) => ours == theirs,
        _ => false,
    }
}

#[cfg(test)]
pub(crate) fn sign(timestamp: i64, payload: &[u8], secret: &str) -> String {
    let signature = signature_mac(timestamp, payload, secret)
        .finalize()
        .into_bytes();
    format!("t={timestamp},v1={}", hex::encode(signature))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "whsec_test";
    const NOW: i64 = 1_750_000_000;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(NOW, 0).unwrap()
    }

    fn payload(version: &str) -> Vec<u8> {
        format!(
            r#"{{"id":"evt_1","object":"event","api_version":"{version}","created":1749999999,"type":"customer.subscription.updated","data":{{"object":{{"id":"sub_1"}}}}}}"#
        )
        .into_bytes()
    }

    fn construct(body: &[u8], header: &str) -> Result<Event, WebhookError> {
        construct_event(body, header, SECRET, now())
    }

    #[test]
    fn matches_a_signature_computed_by_openssl() {
        let expected = "1624ed6eb073685be5cae1bcf200d57c2051b23aad907b6a2d9e045e2b2951da";
        assert_eq!(
            sign(NOW, b"{}", SECRET),
            format!("t=1750000000,v1={expected}")
        );
        let header = format!("t=1750000000,v1={expected}");
        assert_eq!(verify_signature(b"{}", &header, SECRET, now()), Ok(()));
    }

    #[test]
    fn accepts_a_valid_event_and_a_rolled_secret() {
        let body = payload(STRIPE_API_VERSION);
        let header = sign(NOW, &body, SECRET);
        let event = construct(&body, &header).unwrap();
        assert_eq!(event.kind, "customer.subscription.updated");
        assert_eq!(event.created, 1_749_999_999);
        assert_eq!(event.object.unwrap(), br#"{"id":"sub_1"}"#);
        let (time, valid) = header.split_once(',').unwrap();
        let rolled = format!("{time},v1=00ff,v1=zz,v0=ab,{valid}");
        assert!(construct(&body, &rolled).is_ok());
    }

    #[test]
    fn rejects_bad_headers_like_go() {
        let body = payload(STRIPE_API_VERSION);
        let good = sign(NOW, &body, SECRET);
        let signature_only = good.split_once(',').unwrap().1.to_string();
        for (header, expected) in [
            (String::new(), WebhookError::NotSigned),
            ("garbage".into(), WebhookError::InvalidHeader),
            ("t=abc,v1=00".into(), WebhookError::InvalidHeader),
            ("t=1,v1=a=b".into(), WebhookError::InvalidHeader),
            (format!("t={NOW}"), WebhookError::NoValidSignature),
            (format!("t={NOW},v1=zz"), WebhookError::NoValidSignature),
            (signature_only, WebhookError::TooOld),
            (
                sign(NOW, &body, "whsec_other"),
                WebhookError::NoValidSignature,
            ),
        ] {
            assert_eq!(construct(&body, &header).unwrap_err(), expected, "{header}");
        }
        assert_eq!(
            construct(&payload("2026-02-25.clover "), &good).unwrap_err(),
            WebhookError::NoValidSignature
        );
    }

    #[test]
    fn enforces_the_five_minute_tolerance_on_old_signatures_only() {
        let body = payload(STRIPE_API_VERSION);
        assert!(construct(&body, &sign(NOW - 300, &body, SECRET)).is_ok());
        assert_eq!(
            construct(&body, &sign(NOW - 301, &body, SECRET)).unwrap_err(),
            WebhookError::TooOld
        );
        assert!(construct(&body, &sign(NOW + 3600, &body, SECRET)).is_ok());
    }

    #[test]
    fn requires_the_same_release_train() {
        for (version, accepted) in [
            (STRIPE_API_VERSION, true),
            ("2026-09-30.clover", true),
            ("2025-03-31.basil", false),
            ("2024-06-20", false),
            ("", false),
        ] {
            let body = payload(version);
            let result = construct(&body, &sign(NOW, &body, SECRET));
            assert_eq!(result.is_ok(), accepted, "{version}");
        }
    }

    #[test]
    fn rejects_bodies_that_are_not_events() {
        for body in [
            &br#"{"object":"v2.core.event"}"#[..],
            b"null",
            b"[]",
            b"{",
            br#"{"object":"event","api_version":"2026-02-25.clover","data":{}}"#,
        ] {
            assert!(construct(body, &sign(NOW, body, SECRET)).is_err());
        }
    }
}
