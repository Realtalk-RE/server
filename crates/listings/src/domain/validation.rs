use super::images::check_image_url;
use super::links::check_listing_url;
use super::{ListingError, MAX_PHOTOS, NewListing, PROPERTY_TYPES, invalid, parse_code, upper};

const MAX_PRICE: i64 = 100_000_000;

fn trim(value: &mut String) {
    *value = value.trim().to_string();
}

pub fn validate(mut input: NewListing) -> Result<NewListing, ListingError> {
    let market = parse_code(&input.market)
        .map_err(|_| invalid("market must be one of the markets the map covers"))?;
    input.market = market.code.to_string();
    trim(&mut input.title);
    trim(&mut input.address);
    trim(&mut input.city);
    input.state = upper(input.state.trim());
    trim(&mut input.zip_code);
    trim(&mut input.property_type);
    trim(&mut input.listing_url);
    trim(&mut input.image_url);
    input.photo_urls = input
        .photo_urls
        .iter()
        .map(|photo| photo.trim().to_string())
        .filter(|photo| !photo.is_empty())
        .collect();
    if input.photo_urls.is_empty() && !input.image_url.is_empty() {
        input.photo_urls.push(input.image_url.clone());
    }

    let problem = if input.title.is_empty() || input.title.chars().count() > 120 {
        "title must be 1-120 characters"
    } else if input.address.is_empty() || input.address.len() > 200 {
        "address must be 1-200 characters"
    } else if input.city.is_empty() || input.city.len() > 80 {
        "city must be 1-80 characters"
    } else if input.state.len() != 2 {
        "state must be a 2-letter code"
    } else if input.zip_code.len() > 10 {
        "zip code must be at most 10 characters"
    } else if input.latitude < -90.0
        || input.latitude > 90.0
        || input.longitude < -180.0
        || input.longitude > 180.0
        || (input.latitude == 0.0 && input.longitude == 0.0)
    {
        "latitude and longitude must be a real place"
    } else if input.price <= 0 || input.price > MAX_PRICE {
        "price must be between $1 and $100,000,000"
    } else if input.original_price != 0
        && (input.original_price <= input.price || input.original_price > MAX_PRICE)
    {
        "original price must be higher than the price, or 0"
    } else if !(0..=100).contains(&input.bedrooms) {
        "bedrooms must be 0-100"
    } else if input.bathrooms < 0.0 || input.bathrooms > 100.0 {
        "bathrooms must be 0-100"
    } else if !(0..=1_000_000).contains(&input.square_feet) {
        "square feet must be 0-1,000,000"
    } else if !PROPERTY_TYPES.contains(&input.property_type.as_str()) {
        "property type must be Single Family, Condo, Townhouse, Manufactured, Multi-Family or Land"
    } else if !(0..=1000).contains(&input.units) {
        "units must be 0-1000"
    } else if !(0..=1_000_000).contains(&input.rent_estimate) {
        "rent estimate must be 0-1,000,000"
    } else {
        ""
    };
    if !problem.is_empty() {
        return Err(invalid(problem));
    }
    if !input.listing_url.is_empty() {
        check_listing_url(&input.listing_url)?;
    }
    if input.photo_urls.len() > MAX_PHOTOS {
        return Err(invalid(format!("add at most {MAX_PHOTOS} photos")));
    }
    for photo in &input.photo_urls {
        check_image_url(photo)?;
    }
    check_image_url(&input.image_url)?;
    if let Some(cover) = input.photo_urls.first() {
        input.image_url = cover.clone();
    }
    Ok(input)
}
