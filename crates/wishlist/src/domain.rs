use chrono::{DateTime, Utc};

pub const ALL_MARKETS: [&str; 5] = ["PHX", "AUS", "DFW", "IND", "LAS"];
pub const MAX_ITEMS: i64 = 200;

const MAX_LISTING_ID_CHARS: usize = 200;
const MAX_TITLE_CHARS: usize = 200;
const MAX_SPECS_CHARS: usize = 120;
const MAX_IMAGE_BYTES: usize = 2048;

#[derive(Debug, Clone, Default)]
pub struct Item {
    pub listing_id: String,
    pub market: String,
    pub title: String,
    pub specs: String,
    pub image: String,
    pub price: i64,
    pub saved_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("wishlist is full")]
    Full,
    #[error("{0:#}")]
    Store(#[from] anyhow::Error),
}

pub fn validate_listing_id(listing_id: &str) -> Result<String, Error> {
    let listing_id = listing_id.trim();
    if listing_id.is_empty() || listing_id.chars().count() > MAX_LISTING_ID_CHARS {
        return Err(Error::Invalid("listing id is required"));
    }
    Ok(listing_id.to_string())
}

fn validate_market(market: &str) -> Result<String, Error> {
    let market = market.trim().to_uppercase();
    if !ALL_MARKETS.contains(&market.as_str()) {
        return Err(Error::Invalid("market must be one RealTalk covers"));
    }
    Ok(market)
}

pub fn validate_item(item: Item) -> Result<Item, Error> {
    let listing_id = validate_listing_id(&item.listing_id)?;
    let market = validate_market(&item.market)?;
    let title = item.title.trim().to_string();
    let specs = item.specs.trim().to_string();
    let image = item.image.trim().to_string();
    let problem = if item.price <= 0 {
        Some("price must be more than zero")
    } else if title.chars().count() > MAX_TITLE_CHARS {
        Some("title is too long")
    } else if specs.chars().count() > MAX_SPECS_CHARS {
        Some("specs are too long")
    } else if image.len() > MAX_IMAGE_BYTES {
        Some("image link is too long")
    } else {
        None
    };
    match problem {
        Some(message) => Err(Error::Invalid(message)),
        None => Ok(Item {
            listing_id,
            market,
            title,
            specs,
            image,
            ..item
        }),
    }
}
