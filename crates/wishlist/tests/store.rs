#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::Utc;
use rt_wishlist::*;

#[tokio::test]
async fn every_wishlist_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresWishlistStore::new(database.pool.clone());
    let actor = support::account(&database.pool).await;
    let item = Item {
        listing_id: "listing-1".into(),
        market: "PHX".into(),
        title: "Mesa duplex".into(),
        price: 400_000,
        saved_at: Utc::now(),
        ..Item::default()
    };
    store.save(actor, &item, 1).await.unwrap();
    let repriced = Item {
        price: 390_000,
        ..item.clone()
    };
    store.save(actor, &repriced, 1).await.unwrap();
    let second = Item {
        listing_id: "listing-2".into(),
        ..item.clone()
    };
    assert!(matches!(
        store.save(actor, &second, 1).await,
        Err(Error::Full)
    ));

    let saved = store.list(actor).await.unwrap();
    assert_eq!((saved.len(), saved[0].price), (1, 390_000));
    let stranger = support::account(&database.pool).await;
    assert!(store.list(stranger).await.unwrap().is_empty());

    store.remove(actor, &item.listing_id).await.unwrap();
    assert!(store.list(actor).await.unwrap().is_empty());
}
