#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::Utc;
use rt_listings::*;
use uuid::Uuid;

fn record(author: Uuid) -> ListingRecord {
    ListingRecord {
        id: Uuid::new_v4(),
        author_id: author,
        listing: NewListing {
            market: "PHX".into(),
            title: "Mesa duplex".into(),
            address: "1 Main St".into(),
            city: "Mesa".into(),
            state: "AZ".into(),
            zip_code: "85201".into(),
            latitude: 33.4,
            longitude: -111.8,
            price: 400_000,
            original_price: 415_000,
            bedrooms: 3,
            bathrooms: 2.5,
            square_feet: 1600,
            property_type: "Single Family".into(),
            units: 1,
            rent_estimate: 2450,
            listing_url: String::new(),
            image_url: "https://photos.example.test/home.jpg".into(),
            photo_urls: vec![
                "https://photos.example.test/home.jpg".into(),
                "https://photos.example.test/kitchen.jpg".into(),
            ],
        },
        created_at: Utc::now(),
    }
}

#[tokio::test]
async fn every_member_listing_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresMemberStore::new(database.pool.clone());
    let author = support::member(&database.pool).await;
    let stranger = support::account(&database.pool).await;
    assert!(matches!(
        store.create(&record(stranger)).await,
        Err(ListingError::ProfileMissing)
    ));
    let listing = record(author);
    let id = listing.id;
    store.create(&listing).await.unwrap();

    let found = store.get(id).await.unwrap();
    assert_eq!((found.price, found.bedrooms), (400_000, 3));
    assert_eq!(found.bathrooms, 2.5);
    let listed = store.list_by_market("PHX", MAX_LIMIT).await.unwrap();
    assert!(listed.iter().any(|listed| listed.id == id.to_string()));

    let backfill = PostgresPhotoBackfillStore::new(database.pool.clone());
    let hotlinked = backfill.hotlinked("/v1/listing-images").await.unwrap();
    assert!(hotlinked.iter().any(|photo| photo.id == id));
    let refused = backfill
        .save_image_url(id, "https://api.example.test/v1/listing-images/home.jpg")
        .await
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("permission denied"),
        "{refused:#}"
    );

    assert!(matches!(
        store.delete(stranger, id).await,
        Err(ListingError::NotFound)
    ));
    store.delete(author, id).await.unwrap();
    assert!(matches!(store.get(id).await, Err(ListingError::NotFound)));
}
