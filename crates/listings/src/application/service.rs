use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::ports::{
    Geocoder, ListingPageReader, MemberStore, PhotoMirror, Photos, SaleSource, UseCases,
};
use crate::domain::geography::{covered_market_names, market_near};
use crate::domain::links::{
    address_from_query, member_property_type, normalize_address, site_name,
};
use crate::domain::validation::validate;
use crate::domain::{
    LOOKUP_QUERY_MAX_BYTES, Listing, ListingError, ListingRecord, MAX_LIMIT, Market, NewListing,
    PageFacts, PropertyDraft, Source, clamp_limit, first_non_empty, invalid, upper,
};

const SALE_TTL: TimeDelta = TimeDelta::hours(24);
const RENT_TTL: TimeDelta = TimeDelta::days(30);
const RETRY_AFTER: TimeDelta = TimeDelta::minutes(15);
const RENTCAST_PAGE_SIZE: i64 = MAX_LIMIT;
const ADDRESS_NOT_FOUND: &str = "we couldn't find that address, check it and try again";

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;
pub type IdGenerator = Arc<dyn Fn() -> Uuid + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub struct SearchResult {
    pub market: Market,
    pub listings: Vec<Listing>,
    pub third_party_as_of: Option<DateTime<Utc>>,
}

#[derive(Clone)]
struct LookupEntry {
    listing: Listing,
    fetched_at: DateTime<Utc>,
    rent_failed_at: Option<DateTime<Utc>>,
}

impl LookupEntry {
    fn rent_retry_due(&self, now: DateTime<Utc>) -> bool {
        self.rent_failed_at
            .is_some_and(|failed_at| now - failed_at >= RETRY_AFTER)
    }
}

#[derive(Clone, Default)]
struct SaleEntry {
    listings: Vec<Listing>,
    fetched_at: Option<DateTime<Utc>>,
    failed_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Copy)]
struct RentEntry {
    rent: i64,
    fetched_at: DateTime<Utc>,
    failed: bool,
}

#[derive(Default)]
struct Cache {
    sales: HashMap<&'static str, SaleEntry>,
    rents: HashMap<String, RentEntry>,
    lookups: HashMap<String, LookupEntry>,
}

pub struct Service {
    sale: Option<Arc<dyn SaleSource>>,
    geocoder: Option<Arc<dyn Geocoder>>,
    pages: Option<Arc<dyn ListingPageReader>>,
    mirror: Option<Arc<dyn PhotoMirror>>,
    photos: Option<Arc<dyn Photos>>,
    members: Arc<dyn MemberStore>,
    now: Clock,
    new_id: IdGenerator,
    cache: Arc<Mutex<Cache>>,
}

impl Service {
    pub fn new(sale: Option<Arc<dyn SaleSource>>, members: Arc<dyn MemberStore>) -> Self {
        Self {
            sale,
            geocoder: None,
            pages: None,
            mirror: None,
            photos: None,
            members,
            now: Arc::new(Utc::now),
            new_id: Arc::new(Uuid::new_v4),
            cache: Arc::default(),
        }
    }

    pub fn with_geocoder(mut self, geocoder: Arc<dyn Geocoder>) -> Self {
        self.geocoder = Some(geocoder);
        self
    }

    pub fn with_page_reader(mut self, pages: Arc<dyn ListingPageReader>) -> Self {
        self.pages = Some(pages);
        self
    }

    pub fn with_photo_mirror(mut self, mirror: Arc<dyn PhotoMirror>) -> Self {
        self.mirror = Some(mirror);
        self
    }

    pub fn with_photos(mut self, photos: Arc<dyn Photos>) -> Self {
        self.photos = Some(photos);
        self
    }

    pub fn with_clock(mut self, now: Clock) -> Self {
        self.now = now;
        self
    }

    pub fn with_id_generator(mut self, new_id: IdGenerator) -> Self {
        self.new_id = new_id;
        self
    }

    fn now(&self) -> DateTime<Utc> {
        (self.now)()
    }

    async fn sale_listings(&self, market: Market) -> (Vec<Listing>, Option<DateTime<Utc>>) {
        let Some(sale) = self.sale.clone() else {
            return (Vec::new(), None);
        };
        let mut cache = self.cache.clone().lock_owned().await;
        let now = self.now();
        let mut entry = cache.sales.get(market.code).cloned().unwrap_or_default();
        let fresh = entry.fetched_at.is_some_and(|at| now - at < SALE_TTL);
        let backing_off = entry.failed_at.is_some_and(|at| now - at < RETRY_AFTER);
        if fresh || backing_off {
            return (entry.listings, entry.fetched_at);
        }

        let refresh = tokio::spawn(async move {
            match sale.sale_listings(market, RENTCAST_PAGE_SIZE).await {
                Ok(mut listings) => {
                    listings.sort_by_key(|listing| std::cmp::Reverse(listing.listed_at));
                    cache.sales.insert(
                        market.code,
                        SaleEntry {
                            listings: listings.clone(),
                            fetched_at: Some(now),
                            failed_at: None,
                        },
                    );
                    (listings, Some(now))
                }
                Err(error) => {
                    entry.failed_at = Some(now);
                    cache.sales.insert(market.code, entry.clone());
                    tracing::error!(market = market.code, %error, "Third-party listings");
                    (entry.listings, entry.fetched_at)
                }
            }
        });
        refresh.await.unwrap_or_else(|error| {
            tracing::error!(market = market.code, %error, "Third-party listings");
            (Vec::new(), None)
        })
    }

    async fn cached_sale(&self, id: &str) -> Option<Listing> {
        let cache = self.cache.lock().await;
        cache
            .sales
            .values()
            .flat_map(|entry| &entry.listings)
            .find(|listing| listing.id == id)
            .cloned()
    }

    async fn with_cached_rent(&self, mut listing: Listing) -> Listing {
        let cache = self.cache.lock().await;
        if let Some(entry) = cache.rents.get(&listing.id)
            && !entry.failed
            && self.now() - entry.fetched_at < RENT_TTL
        {
            listing.rent_estimate = entry.rent;
        }
        listing
    }

    async fn with_rent(&self, sale: &dyn SaleSource, mut listing: Listing) -> Listing {
        if listing.source != Source::RentCast
            || listing.rent_estimate > 0
            || listing.address.is_empty()
        {
            return listing;
        }
        let (entry, now) = {
            let cache = self.cache.lock().await;
            (cache.rents.get(&listing.id).copied(), self.now())
        };
        if let Some(entry) = entry {
            if entry.failed && now - entry.fetched_at < RETRY_AFTER {
                return listing;
            }
            if !entry.failed && now - entry.fetched_at < RENT_TTL {
                listing.rent_estimate = entry.rent;
                return listing;
            }
        }

        let estimate = sale.rent_estimate(&listing).await;
        let mut cache = self.cache.lock().await;
        let (rent, failed) = match estimate {
            Ok(rent) => {
                listing.rent_estimate = rent;
                (rent, false)
            }
            Err(error) => {
                tracing::error!(listing = %listing.id, %error, "Rent estimate");
                (0, true)
            }
        };
        cache.rents.insert(
            listing.id.clone(),
            RentEntry {
                rent,
                fetched_at: now,
                failed,
            },
        );
        listing
    }

    async fn locate(&self, address: &str) -> Result<Listing, ListingError> {
        let mut sale_error = ListingError::LookupUnavailable;
        if let Some(sale) = &self.sale {
            match self.lookup_address(sale.as_ref(), address).await {
                Ok(found) => return Ok(found),
                Err(error) => {
                    if !matches!(error, ListingError::NotFound) {
                        tracing::error!(%error, "Address lookup fell back to geocoder");
                    }
                    sale_error = error;
                }
            }
        }
        let Some(geocoder) = &self.geocoder else {
            return Err(match sale_error {
                ListingError::NotFound => invalid(ADDRESS_NOT_FOUND),
                other => other,
            });
        };
        match geocoder.geocode(address).await {
            Ok(place) => Ok(Listing {
                title: place.title,
                address: place.address,
                city: place.city,
                state: place.state,
                zip_code: place.zip_code,
                latitude: place.latitude,
                longitude: place.longitude,
                ..Listing::default()
            }),
            Err(ListingError::NotFound) => Err(invalid(ADDRESS_NOT_FOUND)),
            Err(error) => {
                tracing::error!(%error, "Geocoder failed");
                Err(ListingError::LookupUnavailable)
            }
        }
    }

    async fn lookup_address(
        &self,
        sale: &dyn SaleSource,
        address: &str,
    ) -> Result<Listing, ListingError> {
        let cache_key = normalize_address(address);
        let entry = match self.cached_lookup(&cache_key).await {
            None => self.fetch_lookup(sale, address).await?,
            Some(cached) if cached.rent_retry_due(self.now()) => {
                self.estimate_lookup_rent(sale, cached).await
            }
            Some(cached) => return Ok(cached.listing),
        };
        Ok(self.store_lookup(cache_key, entry).await.listing)
    }

    async fn fetch_lookup(
        &self,
        sale: &dyn SaleSource,
        address: &str,
    ) -> Result<LookupEntry, ListingError> {
        let found = sale.lookup_address(address).await?;
        let has_rent = found.rent_estimate != 0;
        let entry = LookupEntry {
            listing: found,
            fetched_at: self.now(),
            rent_failed_at: None,
        };
        if has_rent {
            return Ok(entry);
        }
        Ok(self.estimate_lookup_rent(sale, entry).await)
    }

    async fn estimate_lookup_rent(
        &self,
        sale: &dyn SaleSource,
        mut entry: LookupEntry,
    ) -> LookupEntry {
        match sale.rent_estimate(&entry.listing).await {
            Ok(rent) => {
                entry.listing.rent_estimate = rent;
                entry.rent_failed_at = None;
            }
            Err(error) => {
                tracing::error!(%error, "Rent estimate for lookup");
                entry.rent_failed_at = Some(self.now());
            }
        }
        entry
    }

    async fn cached_lookup(&self, cache_key: &str) -> Option<LookupEntry> {
        let cache = self.cache.lock().await;
        cache
            .lookups
            .get(cache_key)
            .filter(|entry| self.now() - entry.fetched_at < RENT_TTL)
            .cloned()
    }

    async fn store_lookup(&self, cache_key: String, entry: LookupEntry) -> LookupEntry {
        let mut cache = self.cache.lock().await;
        if let Some(cached) = cache.lookups.get(&cache_key)
            && entry.rent_failed_at.is_some()
            && cached.rent_failed_at.is_none()
            && self.now() - cached.fetched_at < RENT_TTL
        {
            return cached.clone();
        }
        cache.lookups.insert(cache_key, entry.clone());
        entry
    }

    async fn listing_image(&self, page_image: String, found: &Listing) -> String {
        let image = self.mls_photo(found).await;
        let source = if image.is_empty() { page_image } else { image };
        self.compressed_photo(source).await
    }

    async fn page_facts(&self, listing_url: &str) -> PageFacts {
        let Some(pages) = &self.pages else {
            return PageFacts::default();
        };
        if listing_url.is_empty() {
            return PageFacts::default();
        }
        pages.read_page(listing_url).await.unwrap_or_else(|error| {
            tracing::info!(site = %site_name(listing_url), %error, "Listing page not read");
            PageFacts::default()
        })
    }

    async fn compressed_photo(&self, source: String) -> String {
        let Some(mirror) = &self.mirror else {
            return source;
        };
        if source.is_empty() {
            return source;
        }
        match mirror.mirror_listing_photo(&source).await {
            Ok(stored) => stored,
            Err(error) => {
                tracing::warn!(%error, "Listing photo kept uncompressed");
                source
            }
        }
    }

    async fn mls_photo(&self, found: &Listing) -> String {
        let Some(photos) = &self.photos else {
            return String::new();
        };
        if found.title.is_empty() {
            return String::new();
        }
        photos
            .find_photo(&found.title, &found.zip_code)
            .await
            .unwrap_or_else(|error| {
                tracing::info!(%error, "MLS photo not found");
                String::new()
            })
    }
}

#[async_trait]
impl UseCases for Service {
    async fn search(&self, market: Market, limit: i64) -> Result<SearchResult, ListingError> {
        let limit = clamp_limit(limit);
        let members = self
            .members
            .list_by_market(market.code, limit)
            .await
            .context("member listings")?;
        let (sale, third_party_as_of) = self.sale_listings(market).await;

        let posted: HashSet<String> = members
            .iter()
            .map(|listing| normalize_address(&listing.address))
            .collect();
        let page_size = limit as usize;
        let mut merged = members;
        for listing in sale {
            if merged.len() >= page_size {
                break;
            }
            if posted.contains(&normalize_address(&listing.address)) {
                continue;
            }
            merged.push(self.with_cached_rent(listing).await);
        }
        merged.truncate(page_size);
        Ok(SearchResult {
            market,
            listings: merged,
            third_party_as_of,
        })
    }

    async fn get(&self, id: &str) -> Result<Listing, ListingError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(ListingError::NotFound);
        }
        if let Ok(member_id) = Uuid::parse_str(id) {
            return self.members.get(member_id).await;
        }
        let Some(sale) = &self.sale else {
            return Err(ListingError::NotFound);
        };
        let listing = match self.cached_sale(id).await {
            Some(listing) => listing,
            None => sale.sale_listing(id).await?,
        };
        Ok(self.with_rent(sale.as_ref(), listing).await)
    }

    async fn create(&self, actor: Uuid, input: NewListing) -> Result<Listing, ListingError> {
        let record = ListingRecord {
            listing: validate(input)?,
            id: (self.new_id)(),
            author_id: actor,
            created_at: self.now(),
        };
        self.members.create(&record).await?;
        self.members.get(record.id).await
    }

    async fn delete(&self, actor: Uuid, id: &str) -> Result<(), ListingError> {
        let listing_id = Uuid::parse_str(id.trim()).map_err(|_| ListingError::NotFound)?;
        self.members.delete(actor, listing_id).await
    }

    async fn upload_photo(&self, body: Vec<u8>) -> Result<String, ListingError> {
        let Some(mirror) = &self.mirror else {
            return Err(ListingError::PhotosUnavailable);
        };
        mirror.store_listing_photo(body).await
    }

    async fn lookup(&self, query: &str) -> Result<PropertyDraft, ListingError> {
        let query = query.trim();
        if query.is_empty() || query.len() > LOOKUP_QUERY_MAX_BYTES {
            return Err(invalid("paste a listing link or type an address"));
        }
        let (address, mut listing_url) = address_from_query(query)?;
        let found = self.locate(&address).await?;
        let Some(market) = market_near(found.latitude, found.longitude) else {
            return Err(invalid(format!(
                "RealTalk covers {} so far",
                covered_market_names()
            )));
        };
        if listing_url.is_empty() {
            listing_url = found.listing_url.clone();
        }
        let page = self.page_facts(&listing_url).await;
        let image_url = self.listing_image(page.image_url, &found).await;
        let property_type = if page.property_type.is_empty() {
            member_property_type(&found.property_type)
        } else {
            page.property_type
        };
        Ok(PropertyDraft {
            image_url,
            market: market.code.to_string(),
            title: first_non_empty(&[&found.title, &found.address]),
            state: upper(&found.state),
            property_type,
            listing_site: site_name(&listing_url),
            listing_url,
            address: found.address,
            city: found.city,
            zip_code: found.zip_code,
            latitude: found.latitude,
            longitude: found.longitude,
            price: page_or(page.price, found.price),
            bedrooms: page_or(page.bedrooms, found.bedrooms),
            bathrooms: if page.bathrooms > 0.0 {
                page.bathrooms
            } else {
                found.bathrooms
            },
            square_feet: page_or(page.square_feet, found.square_feet),
            units: found.units,
            rent_estimate: found.rent_estimate,
        })
    }
}

fn page_or(from_page: i64, from_source: i64) -> i64 {
    if from_page > 0 {
        from_page
    } else {
        from_source
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
