use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{OnceLock, Weak};

use super::*;
use crate::domain::MARKETS;
use crate::testing::*;

fn phoenix() -> Market {
    MARKETS[4]
}

fn service(sale: &Arc<FakeSale>, store: &Arc<FakeStore>) -> Service {
    Service::new(Some(sale.clone()), store.clone())
}

fn without_sale() -> Service {
    Service::new(None, FakeStore::with(Vec::new()))
}

fn sale_fixture(id: &str, address: &str, listed: &str) -> Listing {
    Listing {
        id: id.into(),
        source: Source::RentCast,
        market: "PHX".into(),
        address: address.into(),
        price: 400_000,
        listed_at: Some(time(listed)),
        ..Listing::default()
    }
}

fn member_fixture(address: &str) -> Listing {
    Listing {
        id: Uuid::new_v4().to_string(),
        source: Source::Member,
        market: "PHX".into(),
        address: address.into(),
        ..Listing::default()
    }
}

#[tokio::test]
async fn search_puts_members_first_and_drops_duplicate_addresses() {
    let member = member_fixture("12 Main St, Mesa, AZ 85201");
    let sale = FakeSale::with(SaleState {
        listings: vec![
            sale_fixture("old", "1 Old Rd, Mesa, AZ 85201", "2026-11-01T00:00:00Z"),
            sale_fixture("dup", "12 MAIN ST,  Mesa, AZ 85201", "2026-11-06T00:00:00Z"),
            sale_fixture("new", "9 New Ave, Mesa, AZ 85201", "2026-11-10T00:00:00Z"),
        ],
        ..SaleState::default()
    });
    let result = service(&sale, &FakeStore::with(vec![member.clone()]))
        .search(phoenix(), 10)
        .await
        .unwrap();
    let ids: Vec<&str> = result.listings.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, [member.id.as_str(), "new", "old"]);
    assert!(result.third_party_as_of.is_some());
}

#[tokio::test]
async fn search_caches_rentcast_per_market() {
    let sale = FakeSale::with(SaleState {
        listings: vec![sale_fixture("a", "1 A St", "2026-11-01T00:00:00Z")],
        ..SaleState::default()
    });
    let clock = FakeClock::new("2026-11-15T12:00:00Z");
    let service = service(&sale, &FakeStore::with(Vec::new())).with_clock(clock.clock());
    for _ in 0..3 {
        service.search(phoenix(), 5).await.unwrap();
    }
    assert_eq!(sale.0.lock().unwrap().search_calls, 1);
    assert_eq!(sale.0.lock().unwrap().last_page_size, RENTCAST_PAGE_SIZE);
    clock.advance(SALE_TTL + TimeDelta::minutes(1));
    service.search(phoenix(), 5).await.unwrap();
    assert_eq!(sale.0.lock().unwrap().search_calls, 2);
}

#[tokio::test]
async fn search_keeps_serving_members_when_rentcast_fails() {
    let sale = FakeSale::with(SaleState {
        fail: true,
        ..SaleState::default()
    });
    let service = service(&sale, &FakeStore::with(vec![member_fixture("x")]));
    for _ in 0..2 {
        let result = service.search(phoenix(), 5).await.unwrap();
        assert_eq!(result.listings.len(), 1);
        assert_eq!(result.third_party_as_of, None);
    }
    assert_eq!(sale.0.lock().unwrap().search_calls, 1);
}

#[tokio::test]
async fn search_without_a_rentcast_key() {
    let result = without_sale().search(phoenix(), 5).await.unwrap();
    assert!(result.listings.is_empty());
    assert_eq!(result.third_party_as_of, None);
}

#[tokio::test]
async fn search_fails_when_the_member_store_fails() {
    let store = FakeStore::with(Vec::new());
    store.0.lock().unwrap().fail = true;
    let error = Service::new(None, store)
        .search(phoenix(), 5)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "member listings: db down");
}

#[tokio::test]
async fn get_fills_and_caches_the_rent_estimate() {
    let sale = FakeSale::with(SaleState {
        listings: vec![sale_fixture(
            "rc-1",
            "1 A St, Mesa, AZ",
            "2026-11-01T00:00:00Z",
        )],
        rent: 2450,
        ..SaleState::default()
    });
    let service = service(&sale, &FakeStore::with(Vec::new()));
    service.search(phoenix(), 5).await.unwrap();
    for _ in 0..2 {
        assert_eq!(service.get("rc-1").await.unwrap().rent_estimate, 2450);
    }
    {
        let state = sale.0.lock().unwrap();
        assert_eq!((state.rent_calls, state.get_calls), (1, 0));
    }
    let result = service.search(phoenix(), 5).await.unwrap();
    assert_eq!(result.listings[0].rent_estimate, 2450);
}

#[tokio::test]
async fn get_fetches_an_uncached_listing_by_id() {
    let sale = FakeSale::with(SaleState {
        by_id: [(
            "rc-9".to_string(),
            sale_fixture("rc-9", "9 B St", "2026-11-01T00:00:00Z"),
        )]
        .into(),
        rent_fail: true,
        ..SaleState::default()
    });
    let service = service(&sale, &FakeStore::with(Vec::new()));
    let got = service.get("rc-9").await.unwrap();
    assert_eq!((got.id.as_str(), got.rent_estimate), ("rc-9", 0));
    assert!(matches!(
        service.get("missing").await,
        Err(ListingError::NotFound)
    ));
}

#[tokio::test]
async fn create_normalizes_and_stores() {
    let store = FakeStore::with(Vec::new());
    let actor = Uuid::new_v4();
    Service::new(None, store.clone())
        .create(actor, valid_listing())
        .await
        .unwrap();
    let state = store.0.lock().unwrap();
    let record = &state.created[0];
    assert_eq!(record.author_id, actor);
    assert_eq!(record.listing.market, "PHX");
    assert_eq!(record.listing.state, "AZ");
    assert_eq!(record.listing.title, "3/2 ranch in Mesa");
}

type Mutation = fn(&mut NewListing);

#[tokio::test]
async fn create_rejects_bad_input() {
    let cases: [(&str, Mutation); 17] = [
        ("unknown market", |l| l.market = "NYC".into()),
        ("empty title", |l| l.title = " ".into()),
        ("no price", |l| l.price = 0),
        ("cut not higher", |l| l.original_price = l.price),
        ("null island", |l| (l.latitude, l.longitude) = (0.0, 0.0)),
        ("bad type", |l| l.property_type = "Castle".into()),
        ("no link", |l| l.listing_url = " ".into()),
        ("not a Zillow link", |l| {
            l.listing_url = "https://www.redfin.com/AZ/Mesa/12-Main-St-85201/home/1".into()
        }),
        ("http link", |l| {
            l.listing_url = "http://zillow.com/x".into()
        }),
        ("javascript link", |l| {
            l.listing_url = "javascript:alert(1)".into()
        }),
        ("credentials in link", |l| {
            l.listing_url = "https://user:pw@zillow.com/x".into()
        }),
        ("state too long", |l| l.state = "Arizona".into()),
        ("another site", |l| {
            l.image_url = "https://evil.example.com/x.jpg".into()
        }),
        ("a lookalike host", |l| {
            l.image_url = "https://zillowstatic.com.evil.example.com/x.jpg".into()
        }),
        ("plain http photo", |l| {
            l.image_url = "http://photos.zillowstatic.com/x.jpg".into()
        }),
        ("photo credentials", |l| {
            l.image_url = "https://user:pw@photos.zillowstatic.com/x.jpg".into()
        }),
        ("an upload key", |l| l.image_url = "users/a/b.jpg".into()),
    ];
    for (name, mutate) in cases {
        let mut input = valid_listing();
        mutate(&mut input);
        let result = without_sale().create(Uuid::new_v4(), input).await;
        assert!(matches!(result, Err(ListingError::Invalid(_))), "{name}");
    }
}

#[tokio::test]
async fn create_keeps_the_zillow_link_and_photo() {
    let store = FakeStore::with(Vec::new());
    let mut input = valid_listing();
    input.image_url = "https://photos.zillowstatic.com/fp/abc-p_e.jpg".into();
    Service::new(None, store.clone())
        .create(Uuid::new_v4(), input.clone())
        .await
        .unwrap();
    let state = store.0.lock().unwrap();
    assert_eq!(state.created[0].listing.image_url, input.image_url);
    assert_eq!(state.created[0].listing.listing_url, input.listing_url);
}

#[tokio::test]
async fn delete_rejects_a_non_uuid() {
    let store = FakeStore::with(Vec::new());
    let service = Service::new(None, store.clone());
    assert!(matches!(
        service.delete(Uuid::new_v4(), "rc-1").await,
        Err(ListingError::NotFound)
    ));
    let id = Uuid::new_v4();
    service
        .delete(Uuid::new_v4(), &id.to_string())
        .await
        .unwrap();
    assert_eq!(store.0.lock().unwrap().deleted, [id]);
}

#[tokio::test]
async fn lookup_fills_a_draft_and_caches_per_address() {
    let sale = mesa_sale(MESA_ADDRESS);
    let service = service(&sale, &FakeStore::with(Vec::new()));
    let draft = service.lookup(MESA_ADDRESS).await.unwrap();
    assert_eq!(draft.market, "PHX");
    assert_eq!(
        (draft.price, draft.bedrooms, draft.rent_estimate),
        (412_500, 3, 2450)
    );
    assert_eq!(draft.listing_url, ZILLOW_LINK);
    assert_eq!(draft.listing_site, "Zillow");
    assert_eq!(draft.title, "1234 E Main St");
    service.lookup(MESA_ADDRESS).await.unwrap();
    let state = sale.0.lock().unwrap();
    assert_eq!((state.lookup_calls, state.rent_calls), (1, 1));
}

#[tokio::test]
async fn lookup_of_a_typed_address_links_to_zillow() {
    let draft = service(&mesa_sale(MESA_ADDRESS), &FakeStore::with(Vec::new()))
        .lookup(MESA_ADDRESS)
        .await
        .unwrap();
    assert_eq!(draft.listing_site, "Zillow");
    assert!(draft.listing_url.starts_with("https://www.zillow.com/"));
}

#[tokio::test]
async fn lookup_rejects_homes_outside_the_markets() {
    let mut seattle = mesa_lookup_fixture();
    (seattle.latitude, seattle.longitude) = (47.6062, -122.3321);
    let sale = FakeSale::with(SaleState {
        by_address: [("1 Pike St, Seattle, WA 98101".to_string(), seattle)].into(),
        ..SaleState::default()
    });
    let error = service(&sale, &FakeStore::with(Vec::new()))
        .lookup("1 Pike St, Seattle, WA 98101")
        .await
        .unwrap_err();
    assert!(matches!(&error, ListingError::Invalid(m) if m.contains("Phoenix")));
}

#[tokio::test]
async fn lookup_errors_without_a_geocoder() {
    let unknown = service(&Arc::new(FakeSale::default()), &FakeStore::with(Vec::new()))
        .lookup("nowhere")
        .await;
    assert!(matches!(unknown, Err(ListingError::Invalid(_))));
    let unavailable = without_sale().lookup("12 Main St, Mesa, AZ").await;
    assert!(matches!(unavailable, Err(ListingError::LookupUnavailable)));
}

const ZILLOW_LINK: &str = "https://www.zillow.com/homes/1234-E-Main-St,-Mesa,-AZ-85201_rb/";
const ZILLOW_ADDRESS: &str = "1234 E Main St Mesa, AZ 85201";

fn zillow_service() -> Service {
    service(&mesa_sale(ZILLOW_ADDRESS), &FakeStore::with(Vec::new()))
}

#[tokio::test]
async fn lookup_carries_the_photo_from_the_listing_page() {
    let images = FakePages::photo(Some("https://photos.zillowstatic.com/fp/abc-p_e.jpg"));
    let draft = zillow_service()
        .with_page_reader(images.clone())
        .lookup(ZILLOW_ADDRESS)
        .await
        .unwrap();
    assert_eq!(Some(draft.image_url), images.image());
    assert_eq!(*images.asked.lock().unwrap(), [ZILLOW_LINK]);
}

#[tokio::test]
async fn lookup_without_a_photo_still_succeeds() {
    let draft = zillow_service()
        .with_page_reader(FakePages::photo(None))
        .lookup(ZILLOW_ADDRESS)
        .await
        .unwrap();
    assert_eq!(draft.image_url, "");
}

#[tokio::test]
async fn lookup_prefers_the_mls_photo_over_the_page() {
    let pages = FakePages::photo(Some("https://photos.zillowstatic.com/page.jpg"));
    let mls = FakeImages::new(Some("https://photos.bridgedataoutput.com/mls.jpg"));
    let draft = zillow_service()
        .with_page_reader(pages.clone())
        .with_photos(mls.clone())
        .lookup(ZILLOW_ADDRESS)
        .await
        .unwrap();
    assert_eq!(Some(draft.image_url), mls.image);
    assert_eq!(*pages.asked.lock().unwrap(), [ZILLOW_LINK]);
    assert_eq!(mls.asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn lookup_falls_back_to_the_page_when_the_mls_has_no_photo() {
    let pages = FakePages::photo(Some("https://photos.zillowstatic.com/page.jpg"));
    let draft = zillow_service()
        .with_page_reader(pages.clone())
        .with_photos(FakeImages::new(None))
        .lookup(ZILLOW_ADDRESS)
        .await
        .unwrap();
    assert_eq!(Some(draft.image_url), pages.image());
}

#[tokio::test]
async fn lookup_uses_the_mirrored_photo_and_keeps_the_source_when_mirroring_fails() {
    let source = "https://photos.zillowstatic.com/page.jpg";
    let stored = FakeImages::new(Some("https://cdn.example.com/a.jpg"));
    let draft = zillow_service()
        .with_page_reader(FakePages::photo(Some(source)))
        .with_photo_mirror(stored.clone())
        .lookup(ZILLOW_ADDRESS)
        .await
        .unwrap();
    assert_eq!(Some(draft.image_url), stored.image);
    assert_eq!(*stored.asked.lock().unwrap(), [source]);

    let draft = zillow_service()
        .with_page_reader(FakePages::photo(Some(source)))
        .with_photo_mirror(FakeImages::new(None))
        .lookup(ZILLOW_ADDRESS)
        .await
        .unwrap();
    assert_eq!(draft.image_url, source);
}

fn geocoded(sale: Option<Arc<dyn SaleSource>>) -> Service {
    Service::new(sale, FakeStore::with(Vec::new()))
        .with_geocoder(Arc::new(FakeGeocoder(mesa_place)))
}

fn failing_sale() -> Arc<FakeSale> {
    FakeSale::with(SaleState {
        fail: true,
        ..SaleState::default()
    })
}

#[tokio::test]
async fn lookup_falls_back_to_the_geocoder() {
    let draft = geocoded(Some(failing_sale()))
        .lookup(MESA_ADDRESS)
        .await
        .unwrap();
    assert_eq!(
        (draft.market.as_str(), draft.city.as_str()),
        ("PHX", "Mesa")
    );
    assert_eq!((draft.price, draft.listing_url.as_str()), (0, ""));

    let draft = geocoded(Some(Arc::new(FakeSale::default())))
        .lookup(MESA_ADDRESS)
        .await
        .unwrap();
    assert_eq!((draft.latitude, draft.listing_site.as_str()), (33.415, ""));

    geocoded(None).lookup(MESA_ADDRESS).await.unwrap();

    let linked = geocoded(Some(failing_sale()))
        .lookup("https://www.redfin.com/AZ/Mesa/1234-E-Main-St-85201/home/987")
        .await;
    assert!(matches!(linked, Err(ListingError::Invalid(_))));
}

#[tokio::test]
async fn lookup_reports_geocoder_outcomes() {
    let nothing = Service::new(
        Some(Arc::new(FakeSale::default())),
        FakeStore::with(Vec::new()),
    )
    .with_geocoder(Arc::new(FakeGeocoder(|| Err(ListingError::NotFound))));
    assert!(matches!(
        nothing.lookup("nowhere").await,
        Err(ListingError::Invalid(_))
    ));

    let down =
        Service::new(Some(failing_sale()), FakeStore::with(Vec::new())).with_geocoder(Arc::new(
            FakeGeocoder(|| Err(ListingError::Other(anyhow::anyhow!("down")))),
        ));
    assert!(matches!(
        down.lookup(MESA_ADDRESS).await,
        Err(ListingError::LookupUnavailable)
    ));
}

fn failing_rent_lookup() -> (Service, Arc<FakeSale>, FakeClock) {
    let sale = mesa_sale(MESA_ADDRESS);
    {
        let mut state = sale.0.lock().unwrap();
        state.rent = 999;
        state.rent_fail = true;
    }
    let clock = FakeClock::new("2026-11-15T12:00:00Z");
    let service = service(&sale, &FakeStore::with(Vec::new())).with_clock(clock.clock());
    (service, sale, clock)
}

async fn lookup_rent(service: &Service) -> i64 {
    service.lookup(MESA_ADDRESS).await.unwrap().rent_estimate
}

fn recover(sale: &FakeSale, rent: i64) {
    let mut state = sale.0.lock().unwrap();
    state.rent = rent;
    state.rent_fail = false;
}

fn calls(sale: &FakeSale) -> (usize, usize) {
    let state = sale.0.lock().unwrap();
    (state.lookup_calls, state.rent_calls)
}

#[tokio::test]
async fn lookup_ignores_the_amount_of_a_failed_rent_estimate() {
    let (service, _, _) = failing_rent_lookup();
    assert_eq!(lookup_rent(&service).await, 0);
}

#[tokio::test]
async fn lookup_retries_a_failed_rent_estimate_after_retry_after() {
    let (service, sale, clock) = failing_rent_lookup();
    lookup_rent(&service).await;
    recover(&sale, 2450);
    clock.advance(RETRY_AFTER);
    assert_eq!(lookup_rent(&service).await, 2450);
    assert_eq!(lookup_rent(&service).await, 2450);
    assert_eq!(calls(&sale), (1, 2));
}

#[tokio::test]
async fn lookup_backs_off_between_failed_rent_estimates() {
    let (service, sale, clock) = failing_rent_lookup();
    lookup_rent(&service).await;
    clock.advance(RETRY_AFTER - TimeDelta::seconds(1));
    lookup_rent(&service).await;
    assert_eq!(calls(&sale), (1, 1));
    clock.advance(TimeDelta::seconds(1));
    lookup_rent(&service).await;
    clock.advance(RETRY_AFTER - TimeDelta::seconds(1));
    lookup_rent(&service).await;
    assert_eq!(calls(&sale), (1, 2));
    clock.advance(TimeDelta::seconds(1));
    lookup_rent(&service).await;
    assert_eq!(calls(&sale), (1, 3));
}

#[tokio::test]
async fn lookup_rent_retry_does_not_extend_the_cached_address() {
    let (service, sale, clock) = failing_rent_lookup();
    lookup_rent(&service).await;
    recover(&sale, 2450);
    clock.advance(RENT_TTL - TimeDelta::hours(1));
    lookup_rent(&service).await;
    clock.advance(TimeDelta::hours(1));
    lookup_rent(&service).await;
    assert_eq!(calls(&sale).0, 2);
}

#[tokio::test]
async fn lookup_caches_a_successful_rent_estimate_of_zero() {
    let (service, sale, clock) = failing_rent_lookup();
    recover(&sale, 0);
    lookup_rent(&service).await;
    clock.advance(RETRY_AFTER);
    lookup_rent(&service).await;
    assert_eq!(calls(&sale), (1, 1));
}

#[derive(Default)]
struct OverlappingRentSale {
    rent_calls: AtomicUsize,
    overlapping: AtomicUsize,
    service: OnceLock<Weak<Service>>,
}

#[async_trait]
impl SaleSource for OverlappingRentSale {
    async fn sale_listings(&self, _: Market, _: i64) -> Result<Vec<Listing>, ListingError> {
        Ok(Vec::new())
    }

    async fn sale_listing(&self, _: &str) -> Result<Listing, ListingError> {
        Err(ListingError::NotFound)
    }

    async fn rent_estimate(&self, _: &Listing) -> Result<i64, ListingError> {
        if self.rent_calls.fetch_add(1, Ordering::SeqCst) > 0 {
            return Ok(2450);
        }
        let service = self.service.get().and_then(Weak::upgrade).unwrap();
        let rent = lookup_rent(&service).await;
        self.overlapping.store(rent as usize, Ordering::SeqCst);
        Err(ListingError::Other(anyhow::anyhow!("rentcast timed out")))
    }

    async fn lookup_address(&self, _: &str) -> Result<Listing, ListingError> {
        Ok(mesa_lookup_fixture())
    }
}

#[tokio::test]
async fn lookup_keeps_a_successful_rent_when_an_overlapping_estimate_fails_later() {
    let sale = Arc::new(OverlappingRentSale::default());
    let service = Arc::new(Service::new(
        Some(sale.clone()),
        FakeStore::with(Vec::new()),
    ));
    sale.service.set(Arc::downgrade(&service)).unwrap();
    let first = lookup_rent(&service).await;
    let later = lookup_rent(&service).await;
    assert_eq!(sale.overlapping.load(Ordering::SeqCst), 2450);
    assert_eq!((first, later), (2450, 2450));
}

#[tokio::test]
async fn lookup_takes_price_and_details_from_the_listing_page() {
    let pages = FakePages::new(Some(PageFacts {
        price: 449_000,
        bedrooms: 4,
        bathrooms: 2.5,
        square_feet: 1_900,
        property_type: "Townhouse".to_string(),
        ..PageFacts::default()
    }));
    let draft = zillow_service()
        .with_page_reader(pages)
        .lookup(ZILLOW_ADDRESS)
        .await
        .unwrap();
    assert_eq!(
        (
            draft.price,
            draft.bedrooms,
            draft.bathrooms,
            draft.square_feet
        ),
        (449_000, 4, 2.5, 1_900)
    );
    assert_eq!(draft.property_type, "Townhouse");
    assert_eq!(draft.rent_estimate, 2450);
}

#[tokio::test]
async fn lookup_keeps_the_source_details_when_the_page_is_blocked() {
    let plain = zillow_service().lookup(ZILLOW_ADDRESS).await.unwrap();
    let blocked = zillow_service()
        .with_page_reader(FakePages::new(None))
        .lookup(ZILLOW_ADDRESS)
        .await
        .unwrap();
    assert_eq!(blocked, plain);
    assert_eq!(blocked.price, 412_500);
}
