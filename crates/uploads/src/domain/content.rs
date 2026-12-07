use std::collections::HashSet;

use super::PictureRejected;

const SNIFF_LENGTH: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentType {
    Jpeg,
    Png,
    WebP,
}

impl ContentType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::WebP => "image/webp",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::WebP => "webp",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        [Self::Jpeg, Self::Png, Self::WebP]
            .into_iter()
            .find(|content_type| content_type.as_str() == value)
    }
}

pub fn is_https_link(link: &str) -> bool {
    link.starts_with("https://") && link.len() > "https://".len()
}

pub fn sniff_image(body: &[u8]) -> Result<ContentType, PictureRejected> {
    let sniffed = detect_content_type(body);
    ContentType::parse(sniffed).ok_or_else(|| {
        PictureRejected::new(format!(
            "the file's content is {sniffed:?}; pictures must be JPEG, PNG or WebP"
        ))
    })
}

pub fn declared_image_type(header: &str) -> Result<ContentType, PictureRejected> {
    let media_type = parse_media_type(header)
        .ok_or_else(|| PictureRejected::new("the picture has no usable content type"))?;
    ContentType::parse(&media_type).ok_or_else(|| {
        PictureRejected::new(format!(
            "pictures must be JPEG, PNG or WebP, not {media_type:?}"
        ))
    })
}

fn is_token_char(character: char) -> bool {
    character.is_ascii_graphic() && !"()<>@,;:\\\"/[]?=".contains(character)
}

fn consume_token(value: &str) -> Option<(&str, &str)> {
    let end = value
        .find(|character| !is_token_char(character))
        .unwrap_or(value.len());
    (end > 0).then(|| value.split_at(end))
}

fn consume_value(value: &str) -> Option<&str> {
    let Some(quoted) = value.strip_prefix('"') else {
        return consume_token(value).map(|(_, rest)| rest);
    };
    let mut characters = quoted.char_indices();
    while let Some((index, character)) = characters.next() {
        match character {
            '"' => return Some(&quoted[index + 1..]),
            '\\' => {
                characters.next();
            }
            '\r' | '\n' => return None,
            _ => {}
        }
    }
    None
}

fn consume_parameter(value: &str) -> Option<(String, &str)> {
    let rest = value.strip_prefix(';')?.trim_start();
    let (name, rest) = consume_token(rest)?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    Some((name.to_ascii_lowercase(), consume_value(rest)?))
}

fn parse_media_type(header: &str) -> Option<String> {
    let end = header.find(';').unwrap_or(header.len());
    let media_type = header[..end].trim().to_lowercase();
    let (_, rest) = consume_token(&media_type)?;
    if !rest.is_empty() {
        let (_, trailing) = consume_token(rest.strip_prefix('/')?)?;
        if !trailing.is_empty() {
            return None;
        }
    }
    let mut parameters = &header[end..];
    let mut seen = HashSet::new();
    loop {
        parameters = parameters.trim_start();
        if parameters.is_empty() {
            return Some(media_type);
        }
        match consume_parameter(parameters) {
            Some((name, rest)) => {
                if !seen.insert(name) {
                    return None;
                }
                parameters = rest;
            }
            None => return (parameters.trim() == ";").then_some(media_type),
        }
    }
}

const HTML_SIGNATURES: [&str; 17] = [
    "<!DOCTYPE HTML",
    "<HTML",
    "<HEAD",
    "<SCRIPT",
    "<IFRAME",
    "<H1",
    "<DIV",
    "<FONT",
    "<TABLE",
    "<A",
    "<STYLE",
    "<TITLE",
    "<B",
    "<BODY",
    "<BR",
    "<P",
    "<!--",
];

const PREFIX_SIGNATURES: [(&[u8], &str); 9] = [
    (b"\x00\x00\x01\x00", "image/x-icon"),
    (b"\x00\x00\x02\x00", "image/x-icon"),
    (b"BM", "image/bmp"),
    (b"GIF87a", "image/gif"),
    (b"GIF89a", "image/gif"),
    (b"\x89PNG\x0D\x0A\x1A\x0A", "image/png"),
    (b"\xFF\xD8\xFF", "image/jpeg"),
    (b"%PDF-", "application/pdf"),
    (b"%!PS-Adobe-", "application/postscript"),
];

const LATE_PREFIX_SIGNATURES: [(&[u8], &str); 11] = [
    (b"\x1A\x45\xDF\xA3", "video/webm"),
    (b"\x00\x01\x00\x00", "font/ttf"),
    (b"OTTO", "font/otf"),
    (b"ttcf", "font/collection"),
    (b"wOFF", "font/woff"),
    (b"wOF2", "font/woff2"),
    (b"\x1F\x8B\x08", "application/x-gzip"),
    (b"PK\x03\x04", "application/zip"),
    (b"Rar!\x1A\x07\x00", "application/x-rar-compressed"),
    (b"Rar!\x1A\x07\x01\x00", "application/x-rar-compressed"),
    (b"\x00\x61\x73\x6D", "application/wasm"),
];

fn is_form(data: &[u8], container: &[u8], kind: &[u8]) -> bool {
    data.len() >= 8 + kind.len() && data.starts_with(container) && data[8..].starts_with(kind)
}

fn is_html(data: &[u8], signature: &str) -> bool {
    data.len() > signature.len()
        && data[..signature.len()].eq_ignore_ascii_case(signature.as_bytes())
        && matches!(data[signature.len()], b' ' | b'>')
}

fn is_mp4(data: &[u8]) -> bool {
    if data.len() < 12 {
        return false;
    }
    let size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    if data.len() < size || !size.is_multiple_of(4) || &data[4..8] != b"ftyp" {
        return false;
    }
    (8..size)
        .step_by(4)
        .any(|start| start != 12 && data.get(start..start + 3) == Some(b"mp4"))
}

fn prefix_match(data: &[u8], signatures: &[(&[u8], &'static str)]) -> Option<&'static str> {
    signatures
        .iter()
        .find(|(signature, _)| data.starts_with(signature))
        .map(|(_, content_type)| *content_type)
}

fn detect_content_type(body: &[u8]) -> &'static str {
    let data = &body[..body.len().min(SNIFF_LENGTH)];
    let start = data
        .iter()
        .position(|byte| !matches!(byte, b'\t' | b'\n' | 0x0C | b'\r' | b' '))
        .unwrap_or(data.len());
    let text = &data[start..];
    if HTML_SIGNATURES
        .iter()
        .any(|signature| is_html(text, signature))
    {
        return "text/html; charset=utf-8";
    }
    if text.starts_with(b"<?xml") {
        return "text/xml; charset=utf-8";
    }
    if data.len() >= 4 && data.starts_with(b"\xFE\xFF") {
        return "text/plain; charset=utf-16be";
    }
    if data.len() >= 4 && data.starts_with(b"\xFF\xFE") {
        return "text/plain; charset=utf-16le";
    }
    if data.len() >= 4 && data.starts_with(b"\xEF\xBB\xBF") {
        return "text/plain; charset=utf-8";
    }
    if is_form(data, b"RIFF", b"WEBPVP") {
        return "image/webp";
    }
    if let Some(content_type) = prefix_match(data, &PREFIX_SIGNATURES) {
        return content_type;
    }
    if is_form(data, b"FORM", b"AIFF") {
        return "audio/aiff";
    }
    if data.starts_with(b"ID3") {
        return "audio/mpeg";
    }
    if data.starts_with(b"OggS\x00") {
        return "application/ogg";
    }
    if data.starts_with(b"MThd\x00\x00\x00\x06") {
        return "audio/midi";
    }
    if is_form(data, b"RIFF", b"AVI ") {
        return "video/avi";
    }
    if is_form(data, b"RIFF", b"WAVE") {
        return "audio/wave";
    }
    if is_mp4(data) {
        return "video/mp4";
    }
    if data.get(34..36) == Some(b"LP") {
        return "application/vnd.ms-fontobject";
    }
    if let Some(content_type) = prefix_match(data, &LATE_PREFIX_SIGNATURES) {
        return content_type;
    }
    let binary = text
        .iter()
        .any(|byte| matches!(byte, 0x00..=0x08 | 0x0B | 0x0E..=0x1A | 0x1C..=0x1F));
    if binary {
        "application/octet-stream"
    } else {
        "text/plain; charset=utf-8"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffing_matches_go() {
        let cases: [(&[u8], &str); 7] = [
            (b"%PDF-1.7", "application/pdf"),
            (b"  <html></html>", "text/html; charset=utf-8"),
            (b"<svg></svg>", "text/plain; charset=utf-8"),
            (b"", "text/plain; charset=utf-8"),
            (b"\x00\x01\x02", "application/octet-stream"),
            (b"RIFF\x24\x00\x00\x00WEBPVP8 ", "image/webp"),
            (b"\x89PNG\r\n\x1a\n", "image/png"),
        ];
        for (body, expected) in cases {
            assert_eq!(detect_content_type(body), expected, "{body:?}");
        }
    }

    #[test]
    fn declared_types_are_parsed_like_go() {
        assert_eq!(declared_image_type("IMAGE/JPEG"), Ok(ContentType::Jpeg));
        assert_eq!(
            declared_image_type("image/png; a=\"b\";"),
            Ok(ContentType::Png)
        );
        for header in ["", "image/png; a", "image/ png", "image/png; a=1; a=2"] {
            assert_eq!(
                declared_image_type(header).unwrap_err().reason,
                "the picture has no usable content type",
                "{header:?}"
            );
        }
        assert_eq!(
            declared_image_type("image/gif").unwrap_err().reason,
            "pictures must be JPEG, PNG or WebP, not \"image/gif\""
        );
    }
}
