use std::net::Ipv6Addr;

pub fn valid_image_url(raw: &str) -> bool {
    if raw.len() > 2048 {
        return false;
    }
    if raw.starts_with('/') && !raw.starts_with("//") {
        return true;
    }
    is_https_url_with_host(raw)
}

fn is_https_url_with_host(raw: &str) -> bool {
    let (url, fragment) = raw.split_once('#').unwrap_or((raw, ""));
    if url.bytes().any(|byte| byte < b' ' || byte == 0x7f) || !valid_escapes(fragment) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let hierarchy = rest.split_once('?').map_or(rest, |(before, _)| before);
    let Some(after_slashes) = hierarchy.strip_prefix("//") else {
        return false;
    };
    let path_start = after_slashes.find('/').unwrap_or(after_slashes.len());
    let (authority, path) = after_slashes.split_at(path_start);
    let host = match authority.rsplit_once('@') {
        Some((userinfo, host)) if valid_userinfo(userinfo) => host,
        Some(_) => return false,
        None => authority,
    };
    !host.is_empty() && valid_host(host) && valid_escapes(path)
}

fn valid_escapes(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.iter().enumerate().all(|(index, &byte)| {
        byte != b'%'
            || bytes
                .get(index + 1..index + 3)
                .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
    })
}

fn valid_userinfo(userinfo: &str) -> bool {
    userinfo
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-._:~!$&'()*+,;=%@".contains(&byte))
        && valid_escapes(userinfo)
}

fn valid_host(host: &str) -> bool {
    if let Some(bracketed) = host.strip_prefix('[') {
        let Some((address, port)) = bracketed.rsplit_once(']') else {
            return false;
        };
        let (address, zone) = match address.split_once("%25") {
            Some((address, zone)) => (address, Some(zone)),
            None => (address, None),
        };
        return !bracketed.contains('[')
            && valid_optional_port(port)
            && zone.is_none_or(|zone| !zone.is_empty() && valid_escapes(zone))
            && address.parse::<Ipv6Addr>().is_ok();
    }
    if host.contains('[') {
        return false;
    }
    if let Some(colon) = host.find(':')
        && !valid_optional_port(&host[colon..])
    {
        return false;
    }
    valid_host_characters(host)
}

fn valid_optional_port(port: &str) -> bool {
    port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
}

fn valid_host_characters(host: &str) -> bool {
    let plain = host.bytes().all(|byte| {
        !byte.is_ascii()
            || byte.is_ascii_alphanumeric()
            || b"-_.~!$&'()*+,;=:[]<>\"%".contains(&byte)
    });
    let escapes_allowed = host.match_indices('%').all(|(index, _)| {
        host.get(index..index + 3).is_some_and(|escape| {
            escape == "%25"
                || matches!(escape.as_bytes()[1], b'8'..=b'9' | b'a'..=b'f' | b'A'..=b'F')
        })
    });
    plain && valid_escapes(host) && escapes_allowed
}
