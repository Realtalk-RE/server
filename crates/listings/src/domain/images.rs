use std::sync::{LazyLock, PoisonError, RwLock};

use super::url as go_url;
use super::{ListingError, invalid};

const LISTING_IMAGE_MAX_LENGTH: usize = 2048;
const LISTING_PAGE_HOSTS: [&str; 3] = ["zillow.com", "realtor.com", "redfin.com"];

static LISTING_IMAGE_HOSTS: LazyLock<RwLock<Vec<String>>> = LazyLock::new(|| {
    RwLock::new(
        ["zillowstatic.com", "rdcpix.com", "ssl.cdn-redfin.com"]
            .map(String::from)
            .to_vec(),
    )
});

fn host_in<S: AsRef<str>>(host: &str, domains: &[S]) -> bool {
    let host = host.to_lowercase();
    domains.iter().any(|domain| {
        let domain = domain.as_ref();
        host == domain
            || host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

pub fn allow_image_hosts<S: AsRef<str>>(hosts: impl IntoIterator<Item = S>) {
    let mut allowed = LISTING_IMAGE_HOSTS
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    for host in hosts {
        let host = host.as_ref();
        if !host.is_empty() && !host_in(host, &allowed) {
            allowed.push(host.to_lowercase());
        }
    }
}

fn is_image_host(host: &str) -> bool {
    host_in(
        host,
        &LISTING_IMAGE_HOSTS
            .read()
            .unwrap_or_else(PoisonError::into_inner),
    )
}

pub fn is_listing_page_host(host: &str) -> bool {
    host_in(host, &LISTING_PAGE_HOSTS)
}

fn is_allowed_image(raw: &str) -> bool {
    let Some(parsed) = go_url::parse(raw) else {
        return false;
    };
    let Ok(browser) = ::url::Url::parse(raw) else {
        return false;
    };
    raw.len() <= LISTING_IMAGE_MAX_LENGTH
        && parsed.scheme == "https"
        && !parsed.has_user
        && is_image_host(&parsed.hostname)
        && browser.scheme() == "https"
        && browser.username().is_empty()
        && browser.password().is_none()
        && browser.host_str().is_some_and(is_image_host)
}

pub fn check_image_url(raw: &str) -> Result<(), ListingError> {
    if raw.is_empty() || is_allowed_image(raw) {
        return Ok(());
    }
    Err(invalid(
        "the photo must come from the Zillow, Realtor.com or Redfin listing",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listing_site_photos_pass() {
        assert!(check_image_url("").is_ok());
        assert!(check_image_url("https://photos.zillowstatic.com/fp/abc-p_e.jpg").is_ok());
        assert!(check_image_url("https://ssl.cdn-redfin.com/a.jpg").is_ok());
        for raw in [
            "https://evil.example.com/x.jpg",
            "https://zillowstatic.com.evil.example.com/x.jpg",
            "https://evilzillowstatic.com/x.jpg",
            "https://cdn-redfin.com/x.jpg",
            "http://photos.zillowstatic.com/x.jpg",
            "https://user:pw@photos.zillowstatic.com/x.jpg",
            "https://evil.example.com\\@photos.zillowstatic.com/x.jpg",
            "https://evil.example.com#@photos.zillowstatic.com",
            "https:photos.zillowstatic.com/x.jpg",
            " https://photos.zillowstatic.com/x.jpg",
            "users/abc/def.jpg",
        ] {
            assert!(check_image_url(raw).is_err(), "{raw}");
        }
        let long = format!("https://rdcpix.com/{}", "a".repeat(2048));
        assert!(check_image_url(&long).is_err());
    }

    #[test]
    fn extra_hosts_can_be_allowed() {
        assert!(check_image_url("https://cdn.allowed.test/a.jpg").is_err());
        allow_image_hosts(["", "Allowed.test"]);
        assert!(check_image_url("https://cdn.allowed.test/a.jpg").is_ok());
        assert!(check_image_url("https://notallowed.test/a.jpg").is_err());
    }
}
