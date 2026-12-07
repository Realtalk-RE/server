#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::Utc;
use rt_ads::*;
use uuid::Uuid;

fn ad(account: Uuid) -> Ad {
    Ad {
        id: Uuid::new_v4(),
        account_id: account,
        headline: "Rent smarter".into(),
        body: "Numbers first.".into(),
        cta: "See more".into(),
        url: "https://example.test/ad".into(),
        topic: Topic::News,
        status: AdStatus::Pending,
        created_at: Utc::now(),
        views: 0,
        clicks: 0,
    }
}

#[tokio::test]
async fn every_ad_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresAdStore::new(database.pool.clone());
    let owner = support::account(&database.pool).await;
    let reviewer = support::account(&database.pool).await;
    let first = ad(owner);
    store.create_ad(&first).await.unwrap();
    assert_eq!(store.balance_cents(owner).await.unwrap(), 0);

    let pending = store.pending_ads(reviewer, 1000).await.unwrap();
    assert!(pending.iter().any(|pending| pending.id == first.id));
    assert!(
        store
            .review(reviewer, first.id, AdStatus::Active)
            .await
            .unwrap()
    );
    let session = format!("cs_{}", Uuid::new_v4());
    for _ in 0..2 {
        store
            .credit_top_up(Uuid::new_v4(), owner, &session, 1000)
            .await
            .unwrap();
    }
    assert_eq!(store.balance_cents(owner).await.unwrap(), 1000);
    assert!(
        store
            .serve_ad(Topic::News, PRICE_CENTS_PER_VIEW)
            .await
            .unwrap()
            .is_some()
    );
    for kind in [EventKind::Impression, EventKind::Click] {
        store
            .record_event(Uuid::new_v4(), first.id, kind)
            .await
            .unwrap();
    }
    let owned = store.ads_for_account(owner, 10).await.unwrap();
    assert_eq!((owned.len(), owned[0].views, owned[0].clicks), (1, 1, 1));
    assert_eq!(
        store.balance_cents(owner).await.unwrap(),
        1000 - PRICE_CENTS_PER_VIEW
    );
    assert_eq!(store.active_ad_url(first.id).await.unwrap(), first.url);

    assert!(
        store
            .change_own_status(owner, first.id, &[AdStatus::Active], AdStatus::Paused)
            .await
            .unwrap()
    );
    assert!(matches!(
        store.active_ad_url(first.id).await,
        Err(AdError::NotFound)
    ));

    for _ in 1..MAX_ACCOUNT_ADS {
        store.create_ad(&ad(owner)).await.unwrap();
    }
    assert!(matches!(
        store.create_ad(&ad(owner)).await,
        Err(AdError::TooManyAds)
    ));
}
