#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::{Duration, Utc};
use rt_deals::*;
use serde_json::json;

fn input(title: &str, updated_at: chrono::DateTime<Utc>) -> DealInput {
    DealInput {
        kind: "property".into(),
        stage: "offer".into(),
        title: title.into(),
        sub: "$300,000".into(),
        value: String::new(),
        numbers: json!({ "price": "300000" }),
        snapshot: json!({ "address": title }),
        checks: [("preapproval".to_string(), true)].into(),
        notes: "Seller wants 30 days".into(),
        subs: vec![
            Sub {
                reference: "a1".into(),
                stage: "offer".into(),
                title: "Ask about the roof".into(),
                done: true,
            },
            Sub {
                reference: "a2".into(),
                stage: "escrow".into(),
                title: "Book the inspector".into(),
                done: false,
            },
        ],
        links: vec![Link {
            reference: "l1".into(),
            label: "Listing".into(),
            href: "https://example.com/home".into(),
        }],
        updated_at,
    }
}

#[tokio::test]
async fn every_deal_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresStore::new(database.pool.clone());
    let owner = support::account(&database.pool).await;
    let stranger = support::account(&database.pool).await;
    let now = Utc::now();

    let first = input("12 Elm St", now);
    let saved = store
        .save(owner, "property:12 elm st", &first, now)
        .await
        .unwrap();
    assert_eq!(
        saved,
        Outcome::Stored(Deal {
            key: "property:12 elm st".into(),
            input: first.clone(),
            created_at: now,
        })
    );

    let listed = store.list(owner, 200).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].input.subs, first.subs);
    assert_eq!(listed[0].input.links, first.links);
    assert_eq!(listed[0].input.checks, first.checks);
    assert_eq!(listed[0].input.numbers, first.numbers);
    assert!(store.list(stranger, 200).await.unwrap().is_empty());

    let mut changed = input("12 Elm St", now + Duration::minutes(1));
    changed.stage = "escrow".into();
    changed.subs.truncate(1);
    changed.links.clear();
    assert!(matches!(
        store
            .save(owner, "property:12 elm st", &changed, now)
            .await
            .unwrap(),
        Outcome::Stored(_)
    ));
    let after = store.list(owner, 200).await.unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].input.stage, "escrow");
    assert_eq!(after[0].input.subs.len(), 1);
    assert!(after[0].input.links.is_empty());
    assert_eq!(after[0].created_at, listed[0].created_at);

    let older = input("Old copy", now - Duration::hours(1));
    match store
        .save(owner, "property:12 elm st", &older, now)
        .await
        .unwrap()
    {
        Outcome::Stale(kept) => assert_eq!(kept.input.stage, "escrow"),
        other => panic!("expected stale, got {other:?}"),
    }

    let hijack = store
        .save(stranger, "property:12 elm st", &first, now)
        .await
        .unwrap();
    assert!(matches!(hijack, Outcome::Stored(_)));
    assert_eq!(
        store.list(owner, 200).await.unwrap()[0].input.stage,
        "escrow"
    );

    assert!(store.delete(owner, "property:12 elm st").await.unwrap());
    assert!(!store.delete(owner, "property:12 elm st").await.unwrap());
    assert!(store.list(owner, 200).await.unwrap().is_empty());
    assert_eq!(store.list(stranger, 200).await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_account_holds_at_most_two_hundred_deals() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresStore::new(database.pool.clone());
    let owner = support::account(&database.pool).await;
    let now = Utc::now();
    for number in 0..200 {
        let key = format!("property:{number}");
        let outcome = store
            .save(owner, &key, &input(&key, now), now)
            .await
            .unwrap();
        assert!(matches!(outcome, Outcome::Stored(_)));
    }
    let extra = store
        .save(owner, "property:201", &input("201", now), now)
        .await
        .unwrap();
    assert_eq!(extra, Outcome::Full);
    let again = store
        .save(owner, "property:0", &input("0", now), now)
        .await
        .unwrap();
    assert!(matches!(again, Outcome::Stored(_)));
}
