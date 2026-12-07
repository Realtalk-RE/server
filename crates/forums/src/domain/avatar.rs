use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde_json::Value;

use super::url;

pub const DEFAULT_AVATAR_COUNT: i64 = 1248;

const DEFAULT_AVATAR_PREFIX: &str = "avatar:";
const PLACEHOLDER_PHOTO_HOST: &[u8] = b"img.clerk.com";

const RAW_URL: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);

pub fn default_avatar_token(index: i64) -> String {
    format!("{DEFAULT_AVATAR_PREFIX}{index}")
}

pub fn valid_default_avatar(raw: &str) -> bool {
    let Some(digits) = raw.strip_prefix(DEFAULT_AVATAR_PREFIX) else {
        return false;
    };
    if digits.is_empty() || digits.len() > 4 || (digits.len() > 1 && digits.starts_with('0')) {
        return false;
    }
    digits
        .parse::<i64>()
        .is_ok_and(|index| (0..DEFAULT_AVATAR_COUNT).contains(&index))
}

pub fn is_placeholder_photo(raw: &str) -> bool {
    let Some(parsed) = url::parse(raw) else {
        return false;
    };
    if parsed.host != PLACEHOLDER_PHOTO_HOST {
        return false;
    }
    let path = parsed.path.strip_prefix(b"/").unwrap_or(&parsed.path);
    let mut segment: Vec<u8> = path
        .split(|byte| *byte == b'/')
        .next()
        .unwrap_or_default()
        .to_vec();
    while segment.last() == Some(&b'=') {
        segment.pop();
    }
    segment.retain(|byte| !matches!(byte, b'\r' | b'\n'));
    RAW_URL
        .decode(segment)
        .ok()
        .and_then(|decoded| serde_json::from_slice::<Value>(&decoded).ok())
        .is_some_and(|payload| payload_is_default(&payload))
}

fn payload_is_default(payload: &Value) -> bool {
    let Value::Object(fields) = payload else {
        return false;
    };
    let mut kind = "";
    for (name, value) in fields {
        if !name.eq_ignore_ascii_case("type") {
            continue;
        }
        match value {
            Value::String(text) => kind = text,
            Value::Null => {}
            _ => return false,
        }
    }
    kind == "default"
}
