use super::url as go_url;
use super::{ListingError, PROPERTY_TYPES, invalid};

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

pub fn address_from_query(query: &str) -> Result<String, ListingError> {
    let lower = query.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Err(invalid("type the address instead of a link"));
    }
    Ok(query.to_string())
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
    fn keeps_a_typed_address() {
        let address = address_from_query("12 Main St, Mesa, AZ 85201").unwrap();
        assert_eq!(address, "12 Main St, Mesa, AZ 85201");
    }

    #[test]
    fn links_ask_for_the_address() {
        for link in [
            "https://www.zillow.com/homedetails/1234-E-Main-St-Mesa-AZ-85201/12345_zpid/",
            "HTTP://broker.example.com/listing/42",
        ] {
            assert!(matches!(
                address_from_query(link),
                Err(ListingError::Invalid(_))
            ));
        }
    }
}
