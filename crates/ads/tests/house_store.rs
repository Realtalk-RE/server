#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::{Days, Utc};
use rt_ads::*;
use uuid::Uuid;

fn ad(placement: Placement) -> HouseAd {
    HouseAd {
        id: Uuid::new_v4(),
        content: HouseAdContent {
            sponsor: "Better Guests".into(),
            headline: "Know who’s booking".into(),
            body: "See each guest’s score.".into(),
            cta: "Get early access".into(),
            url: "https://example.test/house".into(),
            image: "/ads/better-guests-request.webp".into(),
            placements: vec![placement],
        },
        status: HouseStatus::Paused,
        created_at: Utc::now(),
        views: 0,
        clicks: 0,
    }
}

#[tokio::test]
async fn house_ads_run_and_count() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresHouseAdStore::new(database.pool.clone());
    let author = support::account(&database.pool).await;
    let colleague = support::account(&database.pool).await;
    let now = Utc::now();
    let today = now.date_naive();

    let seeded = store.ads(author, today).await.unwrap();
    for ad in &seeded {
        assert!(
            store
                .set_status(author, ad.id, HouseStatus::Paused, now)
                .await
                .unwrap()
        );
    }
    assert!(store.live_ad(Placement::Feed).await.unwrap().is_none());

    let first = ad(Placement::Feed);
    assert!(store.create(author, &first).await.unwrap());
    assert!(store.live_ad(Placement::Feed).await.unwrap().is_none());
    assert!(
        store
            .set_status(colleague, first.id, HouseStatus::Active, now)
            .await
            .unwrap()
    );
    let live = store.live_ad(Placement::Feed).await.unwrap().unwrap();
    assert_eq!(live.id, first.id);
    assert!(store.live_ad(Placement::ShortTerm).await.unwrap().is_none());

    let last_week = now.checked_sub_days(Days::new(7)).unwrap();
    for (kind, at) in [
        (EventKind::Impression, now),
        (EventKind::Impression, now),
        (EventKind::Click, now),
        (EventKind::Impression, last_week),
    ] {
        assert!(
            store
                .record(Uuid::new_v4(), first.id, Placement::Feed, kind, at)
                .await
                .unwrap()
        );
    }
    let elsewhere = Placement::ShortTerm;
    assert!(
        !store
            .record(Uuid::new_v4(), first.id, elsewhere, EventKind::Click, now)
            .await
            .unwrap()
    );
    assert!(
        !store
            .record(
                Uuid::new_v4(),
                seeded[0].id,
                Placement::Feed,
                EventKind::Impression,
                now
            )
            .await
            .unwrap()
    );
    let counted = store.ads(author, today).await.unwrap();
    let counted = counted.iter().find(|ad| ad.id == first.id).unwrap();
    assert_eq!((counted.views, counted.clicks), (2, 1));
    let days = store.days(author, last_week.date_naive()).await.unwrap();
    let counts: Vec<_> = days
        .iter()
        .map(|day| (day.day, day.views, day.clicks))
        .collect();
    assert_eq!(counts, [(last_week.date_naive(), 1, 0), (today, 2, 1)]);

    let mut content = first.content.clone();
    content.headline = "New words".into();
    content.placements = vec![Placement::ShortTerm];
    assert!(
        store
            .edit(colleague, first.id, &content, now)
            .await
            .unwrap()
    );
    let moved = store.live_ad(Placement::ShortTerm).await.unwrap().unwrap();
    assert_eq!(moved.content, content);

    let unknown = Uuid::new_v4();
    assert!(!store.edit(author, unknown, &content, now).await.unwrap());
    assert!(
        !store
            .record(unknown, unknown, Placement::Feed, EventKind::Click, now)
            .await
            .unwrap()
    );
    assert_eq!(store.url(unknown).await.unwrap(), None);

    let advertisers = PostgresAdStore::new(database.pool.clone());
    assert_eq!(advertisers.balance_cents(author).await.unwrap(), 0);

    let room = MAX_HOUSE_ADS as usize - seeded.len() - 1;
    for _ in 0..room {
        assert!(store.create(author, &ad(Placement::Feed)).await.unwrap());
    }
    assert!(!store.create(author, &ad(Placement::Feed)).await.unwrap());
}
