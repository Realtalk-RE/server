use super::url as go_url;
use super::{ListingError, PROPERTY_TYPES, invalid, upper};

const LISTING_URL_MAX_LENGTH: usize = 2048;

const KNOWN_SITES: [(&str, &str); 5] = [
    ("zillow.com", "Zillow"),
    ("redfin.com", "Redfin"),
    ("realtor.com", "Realtor.com"),
    ("trulia.com", "Trulia"),
    ("homes.com", "Homes.com"),
];

pub fn check_listing_url(raw: &str) -> Result<(), ListingError> {
    if raw.is_empty() || raw.len() > LISTING_URL_MAX_LENGTH {
        return Err(invalid("listing link must be 1-2048 characters"));
    }
    let valid = go_url::parse(raw).is_some_and(|parsed| {
        parsed.scheme == "https"
            && !parsed.hostname.is_empty()
            && !parsed.has_user
            && parsed.hostname.contains('.')
    });
    if !valid {
        return Err(invalid(
            "listing link must be an https link to the page the home is listed on",
        ));
    }
    Ok(())
}

pub fn site_name(raw_url: &str) -> String {
    let Some(parsed) = go_url::parse(raw_url) else {
        return String::new();
    };
    let lower = parsed.hostname.to_lowercase();
    let host = lower.strip_prefix("www.").unwrap_or(&lower);
    KNOWN_SITES
        .iter()
        .find(|(domain, _)| {
            host == *domain
                || host
                    .strip_suffix(domain)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        })
        .map_or_else(|| host.to_string(), |(_, name)| name.to_string())
}

pub fn normalize_address(address: &str) -> String {
    address
        .to_lowercase()
        .replace([',', '.', '#'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn address_from_query(query: &str) -> Result<(String, String), ListingError> {
    let mut query = query.to_string();
    if query
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    {
        query = format!("https://{}", &query[7..]);
    }
    if !query
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        return Ok((query, String::new()));
    }
    check_listing_url(&query)?;
    let path = go_url::parse(&query).unwrap_or_default().path;
    let address = address_from_listing_path(&site_name(&query), &path);
    if address.is_empty() {
        return Err(invalid(
            "we couldn't read an address from that link, type the address instead",
        ));
    }
    Ok((address, query))
}

fn address_from_listing_path(site: &str, path: &str) -> String {
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    match site {
        "Zillow" => zillow_address(&segments),
        "Redfin" => redfin_address(&segments),
        "Realtor.com" => realtor_address(&segments),
        _ => None,
    }
    .unwrap_or_default()
}

fn zillow_address(segments: &[&str]) -> Option<String> {
    let words: Vec<&str> = segment_after(segments, "homedetails").split('-').collect();
    if words.len() < 4 {
        return None;
    }
    let [street @ .., state, zip] = words.as_slice() else {
        return None;
    };
    (is_zip_code(zip) && state.len() == 2)
        .then(|| format!("{}, {} {zip}", street.join(" "), upper(state)))
}

fn redfin_address(segments: &[&str]) -> Option<String> {
    if segments.len() < 4 || segments[0].len() != 2 {
        return None;
    }
    let state = upper(segments[0]);
    let city = segments[1].replace('-', " ");
    let words: Vec<&str> = segments[2].split('-').collect();
    let (zip, street_words) = words.split_last()?;
    if words.len() < 2 || !is_zip_code(zip) {
        return None;
    }
    let mut street = street_words.join(" ");
    if let Some(unit) = segments[3].strip_prefix("unit-") {
        street.push_str(" Unit ");
        street.push_str(&upper(unit));
    }
    Some(format!("{street}, {city}, {state} {zip}"))
}

fn realtor_address(segments: &[&str]) -> Option<String> {
    let parts: Vec<&str> = segment_after(segments, "realestateandhomes-detail")
        .split('_')
        .collect();
    if parts.len() < 4 || parts[2].len() != 2 || !is_zip_code(parts[3]) {
        return None;
    }
    let street = parts[0].replace('-', " ");
    let city = parts[1].replace('-', " ");
    Some(format!(
        "{street}, {city}, {} {}",
        upper(parts[2]),
        parts[3]
    ))
}

fn segment_after<'a>(segments: &[&'a str], marker: &str) -> &'a str {
    segments
        .windows(2)
        .find(|pair| pair[0] == marker)
        .map_or("", |pair| pair[1])
}

fn is_zip_code(value: &str) -> bool {
    value.len() == 5 && value.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn member_property_type(rentcast_type: &str) -> String {
    if PROPERTY_TYPES.contains(&rentcast_type) {
        rentcast_type.to_string()
    } else if rentcast_type == "Apartment" {
        "Multi-Family".to_string()
    } else {
        String::new()
    }
}

pub fn zillow_property_type(home_type: &str) -> String {
    let normalized = home_type.trim().to_uppercase().replace([' ', '-'], "_");
    match normalized.as_str() {
        "SINGLE_FAMILY" => "Single Family",
        "CONDO" | "APARTMENT" | "COOPERATIVE" => "Condo",
        "TOWNHOUSE" => "Townhouse",
        "MANUFACTURED" | "MOBILE" => "Manufactured",
        "MULTI_FAMILY" => "Multi-Family",
        "LOT" | "LAND" => "Land",
        _ => "",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_zillow_home_types() {
        for (home_type, want) in [
            ("SINGLE_FAMILY", "Single Family"),
            ("single family", "Single Family"),
            ("CONDO", "Condo"),
            ("TOWNHOUSE", "Townhouse"),
            ("MULTI_FAMILY", "Multi-Family"),
            ("multi-family", "Multi-Family"),
            ("MANUFACTURED", "Manufactured"),
            ("LOT", "Land"),
            ("HOME_TYPE_UNKNOWN", ""),
        ] {
            assert_eq!(zillow_property_type(home_type), want, "{home_type}");
        }
    }

    #[test]
    fn names_sites() {
        for (raw, want) in [
            ("https://www.zillow.com/homedetails/x", "Zillow"),
            ("https://redfin.com/AZ/x", "Redfin"),
            ("https://www.realtor.com/x", "Realtor.com"),
            (
                "https://listings.example-broker.com/1",
                "listings.example-broker.com",
            ),
            ("", ""),
        ] {
            assert_eq!(site_name(raw), want, "{raw}");
        }
    }

    #[test]
    fn reads_addresses_from_listing_links() {
        for (link, want) in [
            (
                "https://www.zillow.com/homedetails/1234-E-Main-St-Mesa-AZ-85201/12345_zpid/",
                "1234 E Main St Mesa, AZ 85201",
            ),
            (
                "https://www.redfin.com/AZ/Mesa/1234-E-Main-St-85201/home/987",
                "1234 E Main St, Mesa, AZ 85201",
            ),
            (
                "https://www.redfin.com/TX/Austin/500-Congress-Ave-78701/unit-4b/home/1",
                "500 Congress Ave Unit 4B, Austin, TX 78701",
            ),
            (
                "https://www.realtor.com/realestateandhomes-detail/1234-E-Main-St_Mesa_AZ_85201_M12345-67890",
                "1234 E Main St, Mesa, AZ 85201",
            ),
            (
                "http://zillow.com/homedetails/9-Elm-Ct-Las-Vegas-NV-89101/1_zpid/",
                "9 Elm Ct Las Vegas, NV 89101",
            ),
        ] {
            let (address, listing_url) = address_from_query(link).unwrap();
            assert_eq!(address, want, "{link}");
            assert!(listing_url.starts_with("https://"));
        }
    }

    #[test]
    fn keeps_a_typed_address() {
        let (address, listing_url) = address_from_query("12 Main St, Mesa, AZ 85201").unwrap();
        assert_eq!(address, "12 Main St, Mesa, AZ 85201");
        assert_eq!(listing_url, "");
    }

    #[test]
    fn unreadable_links_ask_for_the_address() {
        for link in [
            "https://www.zillow.com/b/some-building/",
            "https://broker.example.com/listing/42",
        ] {
            assert!(matches!(
                address_from_query(link),
                Err(ListingError::Invalid(_))
            ));
        }
    }
}
