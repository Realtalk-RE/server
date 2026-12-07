use std::net::Ipv6Addr;

#[derive(Debug, Default)]
pub(crate) struct ParsedUrl {
    pub(crate) scheme: String,
    pub(crate) host: Vec<u8>,
    pub(crate) path: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Host,
    Zone,
    Other,
}

pub(crate) fn parse(raw: &str) -> Option<ParsedUrl> {
    let (before, fragment) = raw.split_once('#').unwrap_or((raw, ""));
    let parsed = parse_without_fragment(before)?;
    unescape(fragment, Part::Other)?;
    Some(parsed)
}

fn parse_without_fragment(raw: &str) -> Option<ParsedUrl> {
    if raw.bytes().any(|byte| byte < b' ' || byte == 0x7f) {
        return None;
    }
    let mut parsed = ParsedUrl::default();
    if raw == "*" {
        parsed.path = b"*".to_vec();
        return Some(parsed);
    }
    let (scheme, rest) = split_scheme(raw)?;
    parsed.scheme = scheme.to_ascii_lowercase();
    let mut rest = match rest.strip_suffix('?') {
        Some(stripped) if !stripped.contains('?') => stripped,
        _ => rest.split_once('?').map_or(rest, |(path, _)| path),
    };
    if !rest.starts_with('/') {
        if !parsed.scheme.is_empty() {
            return Some(parsed);
        }
        if rest.split('/').next().unwrap_or_default().contains(':') {
            return None;
        }
    }
    if (!parsed.scheme.is_empty() || !rest.starts_with("///")) && rest.starts_with("//") {
        let after = &rest[2..];
        let end = after.find('/').unwrap_or(after.len());
        parsed.host = parse_authority(&parsed.scheme, &after[..end])?;
        rest = &after[end..];
    }
    parsed.path = unescape(rest, Part::Other)?;
    Some(parsed)
}

fn split_scheme(raw: &str) -> Option<(&str, &str)> {
    for (index, byte) in raw.bytes().enumerate() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' => {}
            b'0'..=b'9' | b'+' | b'-' | b'.' if index > 0 => {}
            b':' if index == 0 => return None,
            b':' => return Some((&raw[..index], &raw[index + 1..])),
            _ => break,
        }
    }
    Some(("", raw))
}

fn parse_authority(scheme: &str, authority: &str) -> Option<Vec<u8>> {
    let Some((userinfo, host)) = authority.rsplit_once('@') else {
        return parse_host(scheme, authority);
    };
    let host = parse_host(scheme, host)?;
    let valid = userinfo
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._:~!$&'()*+,;=%@".contains(c));
    if !valid {
        return None;
    }
    for part in userinfo.splitn(2, ':') {
        unescape(part, Part::Other)?;
    }
    Some(host)
}

fn parse_host(scheme: &str, host: &str) -> Option<Vec<u8>> {
    match host.rfind('[') {
        Some(0) => return parse_ip_literal(host),
        Some(_) => return None,
        None => {}
    }
    if let Some(first) = host.find(':') {
        let last = host.rfind(':').unwrap_or(first);
        let strict = scheme == "http" || scheme == "https";
        let start = if first != last && !strict {
            last
        } else {
            first
        };
        if !valid_port(&host[start..]) {
            return None;
        }
    }
    unescape(host, Part::Host)
}

fn parse_ip_literal(host: &str) -> Option<Vec<u8>> {
    let close = host.rfind(']')?;
    let port = &host[close + 1..];
    if !valid_port(port) {
        return None;
    }
    let inner = &host[1..close];
    let address = match inner.find("%25") {
        Some(zone) => {
            let mut address = unescape(&inner[..zone], Part::Host)?;
            address.extend(unescape(&inner[zone..], Part::Zone)?);
            address
        }
        None => unescape(inner, Part::Host)?,
    };
    let text = std::str::from_utf8(&address).ok()?;
    let (ip, zone) = match text.split_once('%') {
        Some((ip, zone)) => (ip, Some(zone)),
        None => (text, None),
    };
    if zone == Some("") || ip.parse::<Ipv6Addr>().is_err() {
        return None;
    }
    let mut bracketed = vec![b'['];
    bracketed.extend(&address);
    bracketed.push(b']');
    bracketed.extend(port.bytes());
    Some(bracketed)
}

fn valid_port(port: &str) -> bool {
    port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
}

fn host_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-_.~!$&'()*+,;=:[]<>\"".contains(&byte)
}

fn hex_value(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

fn unescape(value: &str, part: Part) -> Option<Vec<u8>> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'%' {
            let high = hex_value(*bytes.get(index + 1)?)?;
            let low = hex_value(*bytes.get(index + 2)?)?;
            let result = high << 4 | low;
            let literal_percent = &bytes[index..index + 3] == b"%25";
            if part == Part::Host && high < 8 && !literal_percent {
                return None;
            }
            if part == Part::Zone && !literal_percent && result != b' ' && !host_byte(result) {
                return None;
            }
            decoded.push(result);
            index += 3;
            continue;
        }
        if part != Part::Other && byte.is_ascii() && !host_byte(byte) {
            return None;
        }
        decoded.push(byte);
        index += 1;
    }
    Some(decoded)
}
