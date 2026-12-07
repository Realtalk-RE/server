use std::net::Ipv6Addr;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoUrl {
    pub scheme: String,
    pub host: String,
    pub has_user: bool,
}

impl GoUrl {
    pub fn hostname(&self) -> &str {
        let host = match self.host.rfind(':') {
            Some(colon) if self.host[colon + 1..].bytes().all(|b| b.is_ascii_digit()) => {
                &self.host[..colon]
            }
            _ => &self.host,
        };
        host.strip_prefix('[')
            .and_then(|inner| inner.strip_suffix(']'))
            .unwrap_or(host)
    }
}

pub fn parse_go_url(raw: &str) -> Option<GoUrl> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let (before_fragment, fragment) = raw.split_once('#').unwrap_or((raw, ""));
    unescape(fragment)?;
    let (scheme, rest) = split_scheme(before_fragment)?;
    let rest = rest.split_once('?').map_or(rest, |(path, _)| path);
    let mut parsed = GoUrl {
        scheme: scheme.to_ascii_lowercase(),
        ..GoUrl::default()
    };
    if !rest.starts_with('/') {
        if !parsed.scheme.is_empty() {
            return Some(parsed);
        }
        if rest
            .split('/')
            .next()
            .is_some_and(|first| first.contains(':'))
        {
            return None;
        }
    }
    let mut path = rest;
    if (!parsed.scheme.is_empty() || !rest.starts_with("///")) && rest.starts_with("//") {
        let after = &rest[2..];
        let end = after.find('/').unwrap_or(after.len());
        let (authority, remainder) = after.split_at(end);
        path = remainder;
        let host = match authority.rsplit_once('@') {
            Some((user, host)) => {
                if !valid_userinfo(user) {
                    return None;
                }
                unescape(user)?;
                parsed.has_user = true;
                host
            }
            None => authority,
        };
        parsed.host = parse_host(host)?;
    }
    unescape(path)?;
    Some(parsed)
}

fn split_scheme(raw: &str) -> Option<(&str, &str)> {
    for (index, byte) in raw.bytes().enumerate() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' => {}
            b'0'..=b'9' | b'+' | b'-' | b'.' if index > 0 => {}
            b':' if index > 0 => return Some((&raw[..index], &raw[index + 1..])),
            b':' => return None,
            _ => break,
        }
    }
    Some(("", raw))
}

fn unescape(value: &str) -> Option<Vec<u8>> {
    let mut bytes = value.bytes();
    let mut decoded = Vec::with_capacity(value.len());
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            decoded.push(byte);
            continue;
        }
        let high = char::from(bytes.next()?).to_digit(16)?;
        let low = char::from(bytes.next()?).to_digit(16)?;
        decoded.push((high * 16 + low) as u8);
    }
    Some(decoded)
}

fn valid_userinfo(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._:~!$&'()*+,;=%@".contains(&b))
}

fn valid_port(value: &str) -> bool {
    value.is_empty()
        || value
            .strip_prefix(':')
            .is_some_and(|port| port.bytes().all(|b| b.is_ascii_digit()))
}

fn valid_host_byte(byte: u8) -> bool {
    byte >= 0x80 || byte.is_ascii_alphanumeric() || b"-_.~!$&'()*+,;=:[]<>\"".contains(&byte)
}

fn unescape_host(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let pair = value.get(index + 1..index + 3)?;
            let byte = u8::from_str_radix(pair, 16).ok()?;
            if byte < 0x80 && pair != "25" {
                return None;
            }
            decoded.push(byte);
            index += 3;
        } else {
            if !valid_host_byte(bytes[index]) {
                return None;
            }
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}

fn parse_host(host: &str) -> Option<String> {
    match host.rfind('[') {
        Some(0) => {
            let close = host.rfind(']')?;
            let port = &host[close + 1..];
            if !valid_port(port) {
                return None;
            }
            let literal = &host[1..close];
            let address = literal.split_once("%25").map_or(literal, |(ip, _)| ip);
            address.parse::<Ipv6Addr>().ok()?;
            Some(host.replacen("%25", "%", 1))
        }
        Some(_) => None,
        None => {
            if let Some(colon) = host.find(':')
                && !valid_port(&host[colon..])
            {
                return None;
            }
            unescape_host(host)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(raw: &str) -> Option<String> {
        parse_go_url(raw).map(|url| url.host)
    }

    #[test]
    fn keeps_what_go_keeps() {
        let parsed = parse_go_url("HTTPS://WWW.Example.com:443/a?x=1#f").unwrap();
        assert_eq!(parsed.scheme, "https");
        assert_eq!(parsed.host, "WWW.Example.com:443");
        assert_eq!(parsed.hostname(), "WWW.Example.com");
        assert_eq!(host("https:example.com").unwrap(), "");
        assert_eq!(host("https://").unwrap(), "");
        assert_eq!(host("").unwrap(), "");
        assert_eq!(parse_go_url("https://[::1]:8/").unwrap().hostname(), "::1");
    }

    #[test]
    fn rejects_what_go_rejects() {
        for raw in [
            "https://exa mple.com",
            "https://example.com:port",
            "https://a:1:2",
            "https://example.com/%zz",
            "https://exa%41mple.com",
            "https://example.com/\n",
            "://missing",
        ] {
            assert!(parse_go_url(raw).is_none(), "{raw}");
        }
    }
}
