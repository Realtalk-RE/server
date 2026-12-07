#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedUrl {
    pub scheme: String,
    pub hostname: String,
    pub has_user: bool,
    pub path: String,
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

fn hex_digit(byte: Option<&u8>) -> Option<u8> {
    char::from(*byte?).to_digit(16).map(|digit| digit as u8)
}

fn unescape(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex_digit(bytes.get(index + 1))?;
            let low = hex_digit(bytes.get(index + 2))?;
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}

fn valid_port(port: &str) -> bool {
    port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
}

fn valid_host_byte(byte: u8) -> bool {
    byte >= 0x80 || byte.is_ascii_alphanumeric() || b"-_.~!$&'()*+,;=:[]<>\"".contains(&byte)
}

fn valid_host_text(host: &str) -> bool {
    let bytes = host.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let (Some(high), Some(_)) = (
                hex_digit(bytes.get(index + 1)),
                hex_digit(bytes.get(index + 2)),
            ) else {
                return false;
            };
            if high < 8 && &bytes[index..index + 3] != b"%25" {
                return false;
            }
            index += 3;
        } else if valid_host_byte(bytes[index]) {
            index += 1;
        } else {
            return false;
        }
    }
    true
}

fn parse_hostname(host: &str) -> Option<String> {
    if host.starts_with('[') {
        let end = host.rfind(']')?;
        if !valid_port(&host[end + 1..]) || !valid_host_text(&host[..=end]) {
            return None;
        }
        return unescape(&host[1..end]);
    }
    let name = match host.rfind(':') {
        Some(colon) if valid_port(&host[colon..]) => &host[..colon],
        Some(_) => return None,
        None => host,
    };
    if !valid_host_text(name) {
        return None;
    }
    unescape(name)
}

fn valid_userinfo(userinfo: &str) -> bool {
    userinfo
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-._:~!$&'()*+,;=%@".contains(&byte))
        && unescape(userinfo).is_some()
}

pub fn parse(raw: &str) -> Option<ParsedUrl> {
    let (without_fragment, fragment) = raw.split_once('#').unwrap_or((raw, ""));
    unescape(fragment)?;
    if without_fragment
        .bytes()
        .any(|byte| byte < b' ' || byte == 0x7f)
    {
        return None;
    }
    let (scheme, rest) = split_scheme(without_fragment)?;
    let mut parsed = ParsedUrl {
        scheme: scheme.to_ascii_lowercase(),
        ..ParsedUrl::default()
    };
    let mut rest = rest.split_once('?').map_or(rest, |(before, _)| before);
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
    if (!parsed.scheme.is_empty() || !rest.starts_with("///")) && rest.starts_with("//") {
        let after = &rest[2..];
        let (authority, path) = after.split_at(after.find('/').unwrap_or(after.len()));
        rest = path;
        let host = match authority.rsplit_once('@') {
            Some((userinfo, host)) => {
                if !valid_userinfo(userinfo) {
                    return None;
                }
                parsed.has_user = true;
                host
            }
            None => authority,
        };
        parsed.hostname = parse_hostname(host)?;
    }
    parsed.path = unescape(rest)?;
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_parts_go_reads() {
        let parsed = parse("HTTPS://user:pw@Photos.Zillowstatic.com:443/a%20b?x=1#f").unwrap();
        assert_eq!(parsed.scheme, "https");
        assert_eq!(parsed.hostname, "Photos.Zillowstatic.com");
        assert!(parsed.has_user);
        assert_eq!(parsed.path, "/a b");
        assert_eq!(parse("https:zillow.com/x").unwrap().hostname, "");
        assert_eq!(parse("12 Main St").unwrap().hostname, "");
    }

    #[test]
    fn rejects_what_go_rejects() {
        for raw in [
            "https://zillow.com\\.evil.example.com/x",
            "https://evil.example.com\\@zillow.com/x",
            "https://zil low.com/x",
            "https://zillow%2ecom/x",
            "https://zillow.com:port/x",
            "https://zillow.com/\tx",
            "https://zillow.com/%zz",
            ":nothing",
        ] {
            assert_eq!(parse(raw), None, "{raw:?}");
        }
    }
}
