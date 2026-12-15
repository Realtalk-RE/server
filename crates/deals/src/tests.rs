use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Duration, TimeZone, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::Saved;
use crate::application::{Clock, DealStore, Outcome, Service};
use crate::domain::{Deal, DealError, DealInput, Link, Sub};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 15, 12, 0, 0).unwrap()
}

fn clock() -> Clock {
    Arc::new(now)
}

fn input() -> DealInput {
    DealInput {
        kind: "property".into(),
        stage: "offer".into(),
        title: "12 Elm St, Phoenix, AZ 85001".into(),
        sub: "$300,000".into(),
        value: String::new(),
        numbers: json!({ "price": "300000" }),
        snapshot: json!({}),
        checks: [("preapproval".to_string(), true)].into(),
        notes: "Seller wants 30 days".into(),
        subs: vec![Sub {
            reference: "a1".into(),
            stage: "offer".into(),
            title: "Ask about the roof".into(),
            done: false,
        }],
        links: vec![Link {
            reference: "l1".into(),
            label: "Listing".into(),
            href: "https://example.com/home".into(),
        }],
        updated_at: now(),
    }
}

#[derive(Default)]
struct Fake {
    answer: Mutex<Option<Outcome>>,
    last: Mutex<Option<DealInput>>,
}

#[async_trait]
impl DealStore for Fake {
    async fn list(&self, _: Uuid, limit: i64) -> anyhow::Result<Vec<Deal>> {
        assert!(limit > 0);
        Ok(vec![])
    }

    async fn save(
        &self,
        _: Uuid,
        key: &str,
        input: &DealInput,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Outcome> {
        *self.last.lock().unwrap() = Some(input.clone());
        let answer = self.answer.lock().unwrap().clone();
        Ok(answer.unwrap_or_else(|| {
            Outcome::Stored(Deal {
                key: key.into(),
                input: input.clone(),
                created_at: now,
            })
        }))
    }

    async fn delete(&self, _: Uuid, _: &str) -> anyhow::Result<bool> {
        Ok(true)
    }
}

fn service(fake: &Arc<Fake>) -> Service {
    Service::new(fake.clone()).with_clock(clock())
}

async fn rejected(change: impl FnOnce(&mut DealInput)) -> bool {
    let mut bad = input();
    change(&mut bad);
    let fake = Arc::new(Fake::default());
    matches!(
        service(&fake).save(Uuid::nil(), "property:x", bad).await,
        Err(DealError::Invalid(_))
    ) && fake.last.lock().unwrap().is_none()
}

#[tokio::test]
async fn a_good_deal_is_saved_whole() {
    let fake = Arc::new(Fake::default());
    let saved = service(&fake)
        .save(Uuid::nil(), "property:12 elm st", input())
        .await
        .unwrap();
    let Saved::Stored(deal) = saved else {
        panic!("expected stored");
    };
    assert_eq!(deal.key, "property:12 elm st");
    assert_eq!(deal.input.subs.len(), 1);
}

#[tokio::test]
async fn bad_fields_never_reach_the_store() {
    assert!(rejected(|d| d.kind = "house".into()).await);
    assert!(rejected(|d| d.stage = "passed".into()).await);
    assert!(rejected(|d| d.title = String::new()).await);
    assert!(rejected(|d| d.notes = "x".repeat(10_001)).await);
    assert!(rejected(|d| d.numbers = json!([1, 2])).await);
    assert!(rejected(|d| d.subs[0].stage = "analyze".into()).await);
    assert!(rejected(|d| d.subs[0].title = String::new()).await);
    assert!(rejected(|d| d.links[0].href = "javascript:alert(1)".into()).await);
    assert!(rejected(|d| d.links[0].href = "ftp://example.com".into()).await);
    assert!(
        rejected(|d| {
            let again = d.subs[0].clone();
            d.subs.push(again);
        })
        .await
    );
    assert!(
        rejected(|d| d.subs = (0..101)
            .map(|i| Sub {
                reference: i.to_string(),
                stage: "offer".into(),
                title: "x".into(),
                done: false,
            })
            .collect())
        .await
    );
}

#[tokio::test]
async fn keys_must_be_trimmed_and_short() {
    let fake = Arc::new(Fake::default());
    let service = service(&fake);
    for key in ["", " padded ", &"k".repeat(201)] {
        assert!(matches!(
            service.save(Uuid::nil(), key, input()).await,
            Err(DealError::Invalid(_))
        ));
    }
}

#[tokio::test]
async fn a_clock_far_in_the_future_is_pulled_back() {
    let fake = Arc::new(Fake::default());
    let mut ahead = input();
    ahead.updated_at = now() + Duration::days(30);
    service(&fake)
        .save(Uuid::nil(), "property:x", ahead)
        .await
        .unwrap();
    let kept = fake.last.lock().unwrap().clone().unwrap();
    assert_eq!(kept.updated_at, now() + Duration::minutes(5));
}

#[tokio::test]
async fn a_full_account_and_a_stale_write_are_told_apart() {
    let fake = Arc::new(Fake::default());
    *fake.answer.lock().unwrap() = Some(Outcome::Full);
    assert!(matches!(
        service(&fake)
            .save(Uuid::nil(), "property:x", input())
            .await,
        Err(DealError::TooMany)
    ));
    let newer = Deal {
        key: "property:x".into(),
        input: input(),
        created_at: now(),
    };
    *fake.answer.lock().unwrap() = Some(Outcome::Stale(newer.clone()));
    assert_eq!(
        service(&fake)
            .save(Uuid::nil(), "property:x", input())
            .await
            .unwrap(),
        Saved::Stale(newer)
    );
}
