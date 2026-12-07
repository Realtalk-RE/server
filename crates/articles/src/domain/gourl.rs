use std::collections::BTreeMap;
use std::fmt;
use std::net::Ipv6Addr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Path,
    PathSegment,
    Host,
    Zone,
    UserPassword,
    QueryComponent,
    Fragment,
}

fn should_escape(byte: u8, mode: Encoding) -> bool {
    use Encoding::*;
    if byte.is_ascii_alphanumeric() {
        return false;
    }
    if matches!(mode, Host | Zone) && b"!$&'()*+,;=:[]<>\"".contains(&byte) {
        return false;
    }
    match byte {
        b'-' | b'_' | b'.' | b'~' => return false,
        b'$' | b'&' | b'+' | b',' | b'/' | b':' | b';' | b'=' | b'?' | b'@' => match mode {
            Path => return byte == b'?',
            PathSegment => return matches!(byte, b'/' | b';' | b',' | b'?'),
            UserPassword => return matches!(byte, b'@' | b'/' | b'?' | b':'),
            QueryComponent => return true,
            Fragment => return false,
            Host | Zone => {}
        },
        _ => {}
    }
    !(mode == Fragment && matches!(byte, b'!' | b'(' | b')' | b'*'))
}

fn escape(input: &[u8], mode: Encoding) -> String {
    let mut out = String::with_capacity(input.len());
    for &byte in input {
        if byte == b' ' && mode == Encoding::QueryComponent {
            out.push('+');
        } else if should_escape(byte, mode) {
            out.push_str(&format!("%{byte:02X}"));
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

fn unescape(input: &str, mode: Encoding) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'%' {
            let high = hex_value(*bytes.get(index + 1)?)?;
            let low = hex_value(*bytes.get(index + 2)?)?;
            let value = (high << 4) | low;
            let is_percent = &bytes[index..index + 3] == b"%25";
            if mode == Encoding::Host && high < 8 && !is_percent {
                return None;
            }
            if mode == Encoding::Zone
                && !is_percent
                && value != b' '
                && should_escape(value, Encoding::Host)
            {
                return None;
            }
            out.push(value);
            index += 3;
            continue;
        }
        if matches!(mode, Encoding::Host | Encoding::Zone)
            && byte.is_ascii()
            && should_escape(byte, mode)
        {
            return None;
        }
        if byte == b'+' && mode == Encoding::QueryComponent {
            out.push(b' ');
        } else {
            out.push(byte);
        }
        index += 1;
    }
    Some(out)
}

fn valid_encoded(input: &str, mode: Encoding) -> bool {
    input
        .bytes()
        .all(|byte| b"!$&'()*+,;=:@[]%".contains(&byte) || !should_escape(byte, mode))
}

pub fn path_escape(segment: &str) -> String {
    escape(segment.as_bytes(), Encoding::PathSegment)
}

fn query_pairs(raw: &str) -> impl Iterator<Item = (Vec<u8>, Vec<u8>)> + '_ {
    raw.split('&')
        .filter(|pair| !pair.is_empty() && !pair.contains(';'))
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((
                unescape(key, Encoding::QueryComponent)?,
                unescape(value, Encoding::QueryComponent)?,
            ))
        })
}

pub fn query_value(raw: &str, name: &str) -> String {
    query_pairs(raw)
        .find(|(key, _)| key == name.as_bytes())
        .map(|(_, value)| String::from_utf8_lossy(&value).into_owned())
        .unwrap_or_default()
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

fn valid_optional_port(port: &str) -> bool {
    port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
}

fn parse_ip_literal(host: &str) -> Option<Vec<u8>> {
    let close = host.rfind(']')?;
    let colon_port = &host[close + 1..];
    if !valid_optional_port(colon_port) {
        return None;
    }
    let inner = &host[1..close];
    let (address, zone) = match inner.find("%25") {
        Some(at) => (
            unescape(&inner[..at], Encoding::Host)?,
            unescape(&inner[at..], Encoding::Zone)?,
        ),
        None => (unescape(inner, Encoding::Host)?, Vec::new()),
    };
    let name = [address, zone].concat();
    let text = std::str::from_utf8(&name).ok()?;
    let (ip, zone_name) = match text.split_once('%') {
        Some((ip, zone_name)) => (ip, Some(zone_name)),
        None => (text, None),
    };
    if zone_name == Some("") || ip.parse::<Ipv6Addr>().is_err() {
        return None;
    }
    Some([b"[", name.as_slice(), b"]", colon_port.as_bytes()].concat())
}

fn parse_host(scheme: &str, host: &str) -> Option<Vec<u8>> {
    match host.rfind('[') {
        Some(0) => return parse_ip_literal(host),
        Some(_) => return None,
        None => {}
    }
    if let Some(mut colon) = host.find(':') {
        if !matches!(scheme, "http" | "https") {
            colon = host.rfind(':')?;
        }
        if !valid_optional_port(&host[colon..]) {
            return None;
        }
    }
    unescape(host, Encoding::Host)
}

type UserInfo = (Vec<u8>, Option<Vec<u8>>);

fn parse_userinfo(userinfo: &str) -> Option<UserInfo> {
    let valid = userinfo
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._:~!$&'()*+,;=%@".contains(c));
    if !valid {
        return None;
    }
    match userinfo.split_once(':') {
        Some((name, password)) => Some((
            unescape(name, Encoding::UserPassword)?,
            Some(unescape(password, Encoding::UserPassword)?),
        )),
        None => Some((unescape(userinfo, Encoding::UserPassword)?, None)),
    }
}

fn resolve_path(base: &str, reference: &str) -> String {
    let full = if reference.is_empty() {
        base.to_string()
    } else if !reference.starts_with('/') {
        let end = base.rfind('/').map_or(0, |at| at + 1);
        format!("{}{reference}", &base[..end])
    } else {
        reference.to_string()
    };
    if full.is_empty() {
        return String::new();
    }
    let mut out = String::from("/");
    let mut first = true;
    let mut last = "";
    for element in full.split('/') {
        last = element;
        match element {
            "." => first = false,
            ".." => {
                match out[1..].rfind('/') {
                    Some(at) => out.truncate(at + 1),
                    None => out.truncate(1),
                }
                first = out.len() == 1;
            }
            _ => {
                if !first {
                    out.push('/');
                }
                out.push_str(element);
                first = false;
            }
        }
    }
    if matches!(last, "." | "..") {
        out.push('/');
    }
    if out.len() > 1 && out.as_bytes()[1] == b'/' {
        out.remove(0);
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoUrl {
    pub scheme: String,
    pub opaque: String,
    user: Option<UserInfo>,
    pub host: Vec<u8>,
    pub path: Vec<u8>,
    raw_path: String,
    pub raw_query: String,
    force_query: bool,
    fragment: Vec<u8>,
    raw_fragment: String,
    omit_host: bool,
}

impl GoUrl {
    pub fn parse(raw: &str) -> Option<Self> {
        let (before, fragment) = raw.split_once('#').unwrap_or((raw, ""));
        let mut url = Self::parse_without_fragment(before)?;
        if !fragment.is_empty() {
            url.fragment = unescape(fragment, Encoding::Fragment)?;
            if fragment != escape(&url.fragment, Encoding::Fragment) {
                url.raw_fragment = fragment.to_string();
            }
        }
        Some(url)
    }

    fn parse_without_fragment(raw: &str) -> Option<Self> {
        if raw.bytes().any(|byte| byte < b' ' || byte == 0x7f) {
            return None;
        }
        let mut url = Self::default();
        if raw == "*" {
            url.path = b"*".to_vec();
            return Some(url);
        }
        let (scheme, mut rest) = split_scheme(raw)?;
        url.scheme = scheme.to_ascii_lowercase();
        if rest.ends_with('?') && rest.matches('?').count() == 1 {
            url.force_query = true;
            rest = &rest[..rest.len() - 1];
        } else if let Some((before, query)) = rest.split_once('?') {
            rest = before;
            url.raw_query = query.to_string();
        }
        if !rest.starts_with('/') {
            if !url.scheme.is_empty() {
                url.opaque = rest.to_string();
                return Some(url);
            }
            if rest.split('/').next().unwrap_or_default().contains(':') {
                return None;
            }
        }
        if (!url.scheme.is_empty() || !rest.starts_with("///")) && rest.starts_with("//") {
            let mut authority = &rest[2..];
            rest = "";
            if let Some(slash) = authority.find('/') {
                rest = &authority[slash..];
                authority = &authority[..slash];
            }
            match authority.rfind('@') {
                Some(at) => {
                    url.host = parse_host(&url.scheme, &authority[at + 1..])?;
                    url.user = Some(parse_userinfo(&authority[..at])?);
                }
                None => url.host = parse_host(&url.scheme, authority)?,
            }
        } else if !url.scheme.is_empty() && rest.starts_with('/') {
            url.omit_host = true;
        }
        url.set_path(rest)?;
        Some(url)
    }

    fn set_path(&mut self, raw: &str) -> Option<()> {
        self.path = unescape(raw, Encoding::Path)?;
        self.raw_path = if raw == escape(&self.path, Encoding::Path) {
            String::new()
        } else {
            raw.to_string()
        };
        Some(())
    }

    pub fn escaped_path(&self) -> String {
        if !self.raw_path.is_empty()
            && valid_encoded(&self.raw_path, Encoding::Path)
            && unescape(&self.raw_path, Encoding::Path).as_ref() == Some(&self.path)
        {
            return self.raw_path.clone();
        }
        if self.path == b"*" {
            return "*".to_string();
        }
        escape(&self.path, Encoding::Path)
    }

    pub fn host_string(&self) -> String {
        String::from_utf8_lossy(&self.host).into_owned()
    }

    pub fn path_string(&self) -> String {
        String::from_utf8_lossy(&self.path).into_owned()
    }

    pub fn lowercase_host_without_www(&mut self) {
        let lowered: String = self
            .host_string()
            .chars()
            .map(|character| character.to_lowercase().next().unwrap_or(character))
            .collect();
        self.host = lowered
            .strip_prefix("www.")
            .unwrap_or(&lowered)
            .as_bytes()
            .to_vec();
    }

    pub fn clear_fragment(&mut self) {
        self.fragment.clear();
    }

    pub fn rewrite_query(&mut self, keep: impl Fn(&str) -> bool) {
        let mut values: BTreeMap<Vec<u8>, Vec<Vec<u8>>> = BTreeMap::new();
        for (key, value) in query_pairs(&self.raw_query) {
            values.entry(key).or_default().push(value);
        }
        self.raw_query = values
            .iter()
            .filter(|(key, _)| keep(&String::from_utf8_lossy(key)))
            .flat_map(|(key, list)| {
                let key = escape(key, Encoding::QueryComponent);
                list.iter()
                    .map(move |value| format!("{key}={}", escape(value, Encoding::QueryComponent)))
            })
            .collect::<Vec<_>>()
            .join("&");
    }

    pub fn trim_trailing_slash(&mut self) {
        if self.path.len() > 1 && self.path.ends_with(b"/") {
            self.path.pop();
        }
        self.raw_path.clear();
    }

    pub fn resolve_reference(&self, reference: &Self) -> Self {
        let mut url = reference.clone();
        if reference.scheme.is_empty() {
            url.scheme = self.scheme.clone();
        }
        if !reference.scheme.is_empty() || !reference.host.is_empty() || reference.user.is_some() {
            let _ = url.set_path(&resolve_path(&reference.escaped_path(), ""));
            return url;
        }
        if !reference.opaque.is_empty() {
            url.user = None;
            url.host.clear();
            url.path.clear();
            return url;
        }
        if reference.path.is_empty() && !reference.force_query && reference.raw_query.is_empty() {
            url.raw_query = self.raw_query.clone();
            if reference.fragment.is_empty() {
                url.fragment = self.fragment.clone();
                url.raw_fragment = self.raw_fragment.clone();
            }
        }
        if reference.path.is_empty() && !self.opaque.is_empty() {
            url.opaque = self.opaque.clone();
            url.user = None;
            url.host.clear();
            url.path.clear();
            return url;
        }
        url.host = self.host.clone();
        url.user = self.user.clone();
        let _ = url.set_path(&resolve_path(
            &self.escaped_path(),
            &reference.escaped_path(),
        ));
        url
    }
}

impl fmt::Display for GoUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        if !self.scheme.is_empty() {
            out.push_str(&self.scheme);
            out.push(':');
        }
        if !self.opaque.is_empty() {
            out.push_str(&self.opaque);
        } else {
            let has_authority =
                !self.scheme.is_empty() || !self.host.is_empty() || self.user.is_some();
            let omitted = self.omit_host && self.host.is_empty() && self.user.is_none();
            if has_authority && !omitted {
                if !self.host.is_empty() || !self.path.is_empty() || self.user.is_some() {
                    out.push_str("//");
                }
                if let Some((name, password)) = &self.user {
                    out.push_str(&escape(name, Encoding::UserPassword));
                    if let Some(password) = password {
                        out.push(':');
                        out.push_str(&escape(password, Encoding::UserPassword));
                    }
                    out.push('@');
                }
                out.push_str(&escape(&self.host, Encoding::Host));
            }
            let path = self.escaped_path();
            if !path.is_empty() && !path.starts_with('/') && !self.host.is_empty() {
                out.push('/');
            }
            if out.is_empty() && path.split('/').next().unwrap_or_default().contains(':') {
                out.push_str("./");
            }
            out.push_str(&path);
        }
        if self.force_query || !self.raw_query.is_empty() {
            out.push('?');
            out.push_str(&self.raw_query);
        }
        if !self.fragment.is_empty() {
            out.push('#');
            let raw = &self.raw_fragment;
            if !raw.is_empty()
                && valid_encoded(raw, Encoding::Fragment)
                && unescape(raw, Encoding::Fragment).as_ref() == Some(&self.fragment)
            {
                out.push_str(raw);
            } else {
                out.push_str(&escape(&self.fragment, Encoding::Fragment));
            }
        }
        formatter.write_str(&out)
    }
}
