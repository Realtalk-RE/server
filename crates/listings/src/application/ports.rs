use async_trait::async_trait;
use uuid::Uuid;

use super::service::SearchResult;
use crate::domain::{
    Listing, ListingError, ListingRecord, Market, NewListing, PageFacts, Place, PropertyDraft,
};

#[async_trait]
pub trait SaleSource: Send + Sync {
    async fn sale_listings(&self, market: Market, limit: i64)
    -> Result<Vec<Listing>, ListingError>;
    async fn sale_listing(&self, id: &str) -> Result<Listing, ListingError>;
    async fn rent_estimate(&self, listing: &Listing) -> Result<i64, ListingError>;
    async fn lookup_address(&self, address: &str) -> Result<Listing, ListingError>;
}

#[async_trait]
pub trait MemberStore: Send + Sync {
    async fn list_by_market(&self, market: &str, limit: i64) -> Result<Vec<Listing>, ListingError>;
    async fn get(&self, id: Uuid) -> Result<Listing, ListingError>;
    async fn create(&self, record: &ListingRecord) -> Result<(), ListingError>;
    async fn delete(&self, actor: Uuid, id: Uuid) -> Result<(), ListingError>;
}

#[async_trait]
pub trait Geocoder: Send + Sync {
    async fn geocode(&self, address: &str) -> Result<Place, ListingError>;
}

#[async_trait]
pub trait ListingPageReader: Send + Sync {
    async fn read_page(&self, listing_url: &str) -> anyhow::Result<PageFacts>;
}

#[async_trait]
pub trait PhotoMirror: Send + Sync {
    async fn mirror_listing_photo(&self, source_url: &str) -> anyhow::Result<String>;
    async fn store_listing_photo(&self, body: Vec<u8>) -> Result<String, ListingError>;
}

#[async_trait]
pub trait Photos: Send + Sync {
    async fn find_photo(&self, street: &str, zip_code: &str) -> anyhow::Result<String>;
}

#[async_trait]
pub trait UseCases: Send + Sync {
    async fn search(&self, market: Market, limit: i64) -> Result<SearchResult, ListingError>;
    async fn get(&self, id: &str) -> Result<Listing, ListingError>;
    async fn create(&self, actor: Uuid, input: NewListing) -> Result<Listing, ListingError>;
    async fn delete(&self, actor: Uuid, id: &str) -> Result<(), ListingError>;
    async fn lookup(&self, query: &str) -> Result<PropertyDraft, ListingError>;
    async fn upload_photo(&self, body: Vec<u8>) -> Result<String, ListingError>;
}
