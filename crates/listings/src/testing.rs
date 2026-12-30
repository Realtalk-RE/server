use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use uuid::Uuid;

use crate::application::ports::{
    Geocoder, ListingPageReader, MemberStore, PhotoMirror, Photos, SaleSource,
};
use crate::application::service::Clock;
use crate::domain::{
    Listing, ListingError, ListingRecord, Market, NewListing, PageFacts, Place, Source, invalid,
};

pub fn time(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value).unwrap().to_utc()
}

#[derive(Clone)]
pub struct FakeClock(Arc<Mutex<DateTime<Utc>>>);

impl FakeClock {
    pub fn new(start: &str) -> Self {
        Self(Arc::new(Mutex::new(time(start))))
    }

    pub fn advance(&self, by: TimeDelta) {
        *self.0.lock().unwrap() += by;
    }

    pub fn clock(&self) -> Clock {
        let now = self.0.clone();
        Arc::new(move || *now.lock().unwrap())
    }
}

#[derive(Default)]
pub struct SaleState {
    pub listings: Vec<Listing>,
    pub by_id: HashMap<String, Listing>,
    pub by_address: HashMap<String, Listing>,
    pub rent: i64,
    pub fail: bool,
    pub rent_fail: bool,
    pub search_calls: usize,
    pub get_calls: usize,
    pub rent_calls: usize,
    pub lookup_calls: usize,
    pub last_page_size: i64,
}

#[derive(Default)]
pub struct FakeSale(pub Mutex<SaleState>);

impl FakeSale {
    pub fn with(state: SaleState) -> Arc<Self> {
        Arc::new(Self(Mutex::new(state)))
    }
}

fn boom(message: &str) -> ListingError {
    ListingError::Other(anyhow::anyhow!("{message}"))
}

#[async_trait]
impl SaleSource for FakeSale {
    async fn sale_listings(&self, _: Market, limit: i64) -> Result<Vec<Listing>, ListingError> {
        let mut state = self.0.lock().unwrap();
        state.search_calls += 1;
        state.last_page_size = limit;
        if state.fail {
            return Err(boom("quota used up"));
        }
        Ok(state.listings.clone())
    }

    async fn sale_listing(&self, id: &str) -> Result<Listing, ListingError> {
        let mut state = self.0.lock().unwrap();
        state.get_calls += 1;
        state.by_id.get(id).cloned().ok_or(ListingError::NotFound)
    }

    async fn rent_estimate(&self, _: &Listing) -> Result<i64, ListingError> {
        let mut state = self.0.lock().unwrap();
        state.rent_calls += 1;
        if state.rent_fail {
            return Err(boom("no comps"));
        }
        Ok(state.rent)
    }

    async fn lookup_address(&self, address: &str) -> Result<Listing, ListingError> {
        let mut state = self.0.lock().unwrap();
        state.lookup_calls += 1;
        if state.fail {
            return Err(boom("unexpected status 403"));
        }
        state
            .by_address
            .get(address)
            .cloned()
            .ok_or(ListingError::NotFound)
    }
}

#[derive(Default)]
pub struct StoreState {
    pub listings: Vec<Listing>,
    pub created: Vec<ListingRecord>,
    pub deleted: Vec<Uuid>,
    pub fail: bool,
}

#[derive(Default)]
pub struct FakeStore(pub Mutex<StoreState>);

impl FakeStore {
    pub fn with(listings: Vec<Listing>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(StoreState {
            listings,
            ..StoreState::default()
        })))
    }
}

#[async_trait]
impl MemberStore for FakeStore {
    async fn list_by_market(&self, market: &str, _: i64) -> Result<Vec<Listing>, ListingError> {
        let state = self.0.lock().unwrap();
        if state.fail {
            return Err(boom("db down"));
        }
        Ok(state
            .listings
            .iter()
            .filter(|listing| listing.market == market)
            .cloned()
            .collect())
    }

    async fn get(&self, id: Uuid) -> Result<Listing, ListingError> {
        let state = self.0.lock().unwrap();
        state
            .listings
            .iter()
            .find(|listing| listing.id == id.to_string())
            .cloned()
            .ok_or(ListingError::NotFound)
    }

    async fn create(&self, record: &ListingRecord) -> Result<(), ListingError> {
        let mut state = self.0.lock().unwrap();
        state.created.push(record.clone());
        state.listings.push(Listing {
            id: record.id.to_string(),
            source: Source::Member,
            market: record.listing.market.clone(),
            title: record.listing.title.clone(),
            image_url: record.listing.image_url.clone(),
            photo_urls: record.listing.photo_urls.clone(),
            ..Listing::default()
        });
        Ok(())
    }

    async fn delete(&self, _: Uuid, id: Uuid) -> Result<(), ListingError> {
        self.0.lock().unwrap().deleted.push(id);
        Ok(())
    }
}

pub struct FakeImages {
    pub image: Option<String>,
    pub asked: Mutex<Vec<String>>,
}

impl FakeImages {
    pub fn new(image: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            image: image.map(String::from),
            asked: Mutex::default(),
        })
    }

    fn answer(&self, asked: &str) -> anyhow::Result<String> {
        self.asked.lock().unwrap().push(asked.to_string());
        self.image.clone().ok_or_else(|| anyhow::anyhow!("blocked"))
    }
}

pub struct FakePages {
    pub facts: Option<PageFacts>,
    pub asked: Mutex<Vec<String>>,
}

impl FakePages {
    pub fn new(facts: Option<PageFacts>) -> Arc<Self> {
        Arc::new(Self {
            facts,
            asked: Mutex::default(),
        })
    }

    pub fn photo(image: Option<&str>) -> Arc<Self> {
        Self::new(image.map(|image| PageFacts {
            image_url: image.to_string(),
            ..PageFacts::default()
        }))
    }

    pub fn image(&self) -> Option<String> {
        self.facts.as_ref().map(|facts| facts.image_url.clone())
    }
}

#[async_trait]
impl ListingPageReader for FakePages {
    async fn read_page(&self, listing_url: &str) -> anyhow::Result<PageFacts> {
        self.asked.lock().unwrap().push(listing_url.to_string());
        self.facts.clone().ok_or_else(|| anyhow::anyhow!("blocked"))
    }
}

#[async_trait]
impl Photos for FakeImages {
    async fn find_photo(&self, street: &str, _: &str) -> anyhow::Result<String> {
        self.answer(street)
    }
}

#[async_trait]
impl PhotoMirror for FakeImages {
    async fn mirror_listing_photo(&self, source_url: &str) -> anyhow::Result<String> {
        self.answer(source_url)
    }

    async fn store_listing_photo(&self, body: Vec<u8>) -> Result<String, ListingError> {
        if body.is_empty() {
            return Err(invalid("the photo could not be decoded"));
        }
        self.answer("upload").map_err(ListingError::from)
    }
}

pub struct FakeGeocoder(pub fn() -> Result<Place, ListingError>);

#[async_trait]
impl Geocoder for FakeGeocoder {
    async fn geocode(&self, _: &str) -> Result<Place, ListingError> {
        (self.0)()
    }
}

pub fn mesa_place() -> Result<Place, ListingError> {
    Ok(Place {
        address: "1234 E MAIN ST, MESA, AZ, 85201".into(),
        title: "1234 E MAIN ST".into(),
        city: "Mesa".into(),
        state: "AZ".into(),
        zip_code: "85201".into(),
        latitude: 33.415,
        longitude: -111.79,
    })
}

pub const MESA_ADDRESS: &str = "1234 E Main St, Mesa, AZ 85201";

pub fn mesa_lookup_fixture() -> Listing {
    Listing {
        source: Source::RentCast,
        title: "1234 E Main St".into(),
        address: MESA_ADDRESS.into(),
        city: "Mesa".into(),
        state: "AZ".into(),
        zip_code: "85201".into(),
        latitude: 33.415,
        longitude: -111.79,
        price: 412_500,
        bedrooms: 3,
        bathrooms: 2.0,
        square_feet: 1480,
        property_type: "Single Family".into(),
        listing_url: "https://www.zillow.com/homes/1234-E-Main-St,-Mesa,-AZ-85201_rb/".into(),
        ..Listing::default()
    }
}

pub fn mesa_sale(address: &str) -> Arc<FakeSale> {
    FakeSale::with(SaleState {
        rent: 2450,
        by_address: HashMap::from([(address.to_string(), mesa_lookup_fixture())]),
        ..SaleState::default()
    })
}

pub fn valid_listing() -> NewListing {
    NewListing {
        market: "phx".into(),
        title: "  3/2 ranch in Mesa ".into(),
        address: "12 Main St, Mesa, AZ 85201".into(),
        city: "Mesa".into(),
        state: "az".into(),
        zip_code: "85201".into(),
        latitude: 33.41,
        longitude: -111.83,
        price: 412_500,
        bedrooms: 3,
        bathrooms: 2.0,
        property_type: "Single Family".into(),
        listing_url: "https://www.zillow.com/homedetails/12-Main-St-Mesa-AZ-85201/1_zpid/".into(),
        ..NewListing::default()
    }
}
