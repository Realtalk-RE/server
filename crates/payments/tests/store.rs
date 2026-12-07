#[path = "../../core/tests/support/mod.rs"]
mod support;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use rt_core::db;
use rt_payments::*;
use sqlx::PgPool;
use uuid::Uuid;

const RENEWAL: i64 = 1_900_000_000;

fn at(seconds: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(seconds, 0)
}

fn subscriptions(pool: &PgPool) -> PostgresSubscriptionStore {
    PostgresSubscriptionStore::new(pool.clone())
}

fn stripe_id() -> String {
    format!("sub_{}", Uuid::new_v4())
}

fn stored(account: Uuid, stripe_id: &str, status: &str, event_at: i64) -> Subscription {
    Subscription {
        id: Uuid::new_v4(),
        account_id: account,
        stripe_customer_id: format!("cus_{stripe_id}"),
        stripe_subscription_id: stripe_id.to_string(),
        price_id: "price_m".into(),
        status: status.into(),
        event_at: at(event_at),
        ..Subscription::default()
    }
}

async fn upsert(store: &PostgresSubscriptionStore, records: &[Subscription]) {
    for record in records {
        store.upsert_subscription(record).await.unwrap();
    }
}

async fn current(store: &PostgresSubscriptionStore, account: Uuid) -> Subscription {
    store
        .current_subscription(account)
        .await
        .unwrap()
        .expect("current subscription")
}

#[tokio::test]
async fn late_checkout_and_older_update_never_revive_a_canceled_subscription() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = subscriptions(pool);
    let account = support::account(pool).await;
    let id = stripe_id();
    let undated = Subscription {
        event_at: None,
        ..stored(account, &id, "active", 0)
    };

    upsert(
        &store,
        &[
            stored(account, &id, "canceled", 2000),
            stored(account, &id, "active", 1000),
            stored(account, &id, "active", 3000),
            undated,
        ],
    )
    .await;

    let got = current(&store, account).await;
    assert_eq!((got.status.as_str(), got.event_at), ("canceled", at(2000)));
    let membership = SubscriptionMembership::new(Arc::new(subscriptions(pool)));
    assert!(!membership.has_membership(account).await.unwrap());
}

#[tokio::test]
async fn cancellation_round_trips_and_resume_clears_it() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = subscriptions(pool);
    let account = support::account(pool).await;
    let id = stripe_id();
    let cancelling = Subscription {
        cancel_at_period_end: true,
        cancel_at: at(RENEWAL),
        current_period_end: at(RENEWAL),
        ..stored(account, &id, "active", 1000)
    };
    upsert(&store, &[cancelling]).await;

    let got = current(&store, account).await;
    assert!(got.cancel_at_period_end);
    assert_eq!(got.cancel_at, at(RENEWAL));

    let resumed = Subscription {
        current_period_end: at(RENEWAL),
        ..stored(account, &id, "active", 2000)
    };
    upsert(&store, &[resumed]).await;

    let got = current(&store, account).await;
    assert!(!got.cancel_at_period_end);
    assert_eq!(got.cancel_at, None);
    assert_eq!(got.current_period_end, at(RENEWAL));
}

#[tokio::test]
async fn current_subscription_ranks_live_statuses_first() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = subscriptions(pool);
    for (first, second) in [
        ("active", "canceled"),
        ("trialing", "incomplete_expired"),
        ("past_due", "canceled"),
        ("active", "past_due"),
        ("past_due", "unpaid"),
        ("unpaid", "incomplete"),
        ("incomplete", "canceled"),
        ("some_future_status", "canceled"),
        ("active", "some_future_status"),
    ] {
        let account = support::account(pool).await;
        let wanted = stored(account, &stripe_id(), first, 1000);
        let newer = stored(account, &stripe_id(), second, 2000);
        upsert(&store, &[wanted.clone(), newer]).await;

        let got = current(&store, account).await;
        assert_eq!(
            got.stripe_subscription_id, wanted.stripe_subscription_id,
            "{first} over newer {second}"
        );
    }
}

#[tokio::test]
async fn renewing_subscription_outranks_one_scheduled_to_cancel() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = subscriptions(pool);
    let account = support::account(pool).await;
    let renewing = stored(account, &stripe_id(), "active", 1000);
    let cancelling = Subscription {
        cancel_at: at(RENEWAL),
        current_period_end: at(RENEWAL),
        ..stored(account, &stripe_id(), "active", 2000)
    };
    upsert(&store, &[renewing.clone(), cancelling]).await;

    let got = current(&store, account).await;
    assert_eq!(got.stripe_subscription_id, renewing.stripe_subscription_id);
}

#[tokio::test]
async fn most_recently_ended_subscription_is_shown_when_all_are_terminal() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = subscriptions(pool);
    let account = support::account(pool).await;
    let older = stored(account, &stripe_id(), "canceled", 1000);
    let newer = stored(account, &stripe_id(), "canceled", 2000);
    upsert(&store, &[newer.clone(), older]).await;

    let got = current(&store, account).await;
    assert_eq!(got.stripe_subscription_id, newer.stripe_subscription_id);
}

#[tokio::test]
async fn concurrent_deliveries_converge_on_the_newest_state() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let account = support::account(pool).await;
    let id = stripe_id();
    let mut deliveries = tokio::task::JoinSet::new();
    for index in 0..20 {
        let store = subscriptions(pool);
        let status = if index == 7 { "canceled" } else { "active" };
        let record = stored(account, &id, status, 1000 + index);
        deliveries.spawn(async move { store.upsert_subscription(&record).await.unwrap() });
    }
    deliveries.join_all().await;

    assert_eq!(
        current(&subscriptions(pool), account).await.status,
        "canceled"
    );
}

#[tokio::test]
async fn subscriptions_are_invisible_to_other_accounts() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = subscriptions(pool);
    let account = support::account(pool).await;
    let attacker = support::account(pool).await;
    let id = stripe_id();
    upsert(&store, &[stored(account, &id, "active", 1000)]).await;

    assert!(
        store
            .find_subscription(attacker, &id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .find_subscription(account, &id)
            .await
            .unwrap()
            .is_some()
    );
    let takeover = stored(attacker, &id, "canceled", 2000);
    assert!(store.upsert_subscription(&takeover).await.is_err());
    assert_eq!(current(&store, account).await.status, "active");
}

fn pending_for(account: Uuid, price_id: &str) -> PendingCheckout {
    let expires = Utc::now() + TimeDelta::hours(1);
    PendingCheckout {
        account_id: account,
        attempt_id: Uuid::new_v4(),
        price_id: price_id.into(),
        customer_id: String::new(),
        return_base_url: "https://realtalk.test".into(),
        session_id: String::new(),
        expires_at: DateTime::from_timestamp(expires.timestamp(), 0).unwrap(),
    }
}

#[tokio::test]
async fn concurrent_reservations_share_one_attempt() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let account = support::account(pool).await;
    let mut reservations = tokio::task::JoinSet::new();
    for _ in 0..12 {
        let store = subscriptions(pool);
        let proposed = pending_for(account, "price_m");
        reservations.spawn(async move {
            store
                .reserve_pending_checkout(&proposed)
                .await
                .unwrap()
                .attempt_id
        });
    }
    let mut attempts = reservations.join_all().await;
    attempts.sort();
    attempts.dedup();

    assert_eq!(attempts.len(), 1);
}

#[tokio::test]
async fn pending_checkout_lifecycle() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = subscriptions(pool);
    let account = support::account(pool).await;
    let first = pending_for(account, "price_m");
    let reserved = store.reserve_pending_checkout(&first).await.unwrap();
    assert_eq!(reserved.attempt_id, first.attempt_id);

    let unknown = store
        .save_checkout_session(account, Uuid::new_v4(), "cs_wrong")
        .await
        .unwrap();
    assert!(!unknown);
    let saved = store
        .save_checkout_session(account, first.attempt_id, "cs_1")
        .await
        .unwrap();
    assert!(saved);
    store
        .release_pending_checkout(account, first.attempt_id)
        .await
        .unwrap();
    let kept = store
        .reserve_pending_checkout(&pending_for(account, "price_y"))
        .await
        .unwrap();
    assert_eq!(kept.session_id, "cs_1");
    assert_eq!(kept.price_id, "price_m");
    assert_eq!(kept.customer_id, "");
    assert_eq!(kept.expires_at, first.expires_at);

    let next = PendingCheckout {
        customer_id: "cus_1".into(),
        ..pending_for(account, "price_y")
    };
    assert!(
        !store
            .replace_pending_checkout(Uuid::new_v4(), &next)
            .await
            .unwrap()
    );
    assert!(
        store
            .replace_pending_checkout(first.attempt_id, &next)
            .await
            .unwrap()
    );
    let got = store
        .reserve_pending_checkout(&pending_for(account, "price_z"))
        .await
        .unwrap();
    assert_eq!(got.attempt_id, next.attempt_id);
    assert_eq!(got.session_id, "");
    assert_eq!(got.customer_id, "cus_1");

    store
        .release_pending_checkout(account, next.attempt_id)
        .await
        .unwrap();
    let last = pending_for(account, "price_z");
    let got = store.reserve_pending_checkout(&last).await.unwrap();
    assert_eq!(got.attempt_id, last.attempt_id);
}

#[tokio::test]
async fn pending_checkouts_are_invisible_to_other_accounts() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = subscriptions(pool);
    let account = support::account(pool).await;
    let attacker = support::account(pool).await;
    let victim = pending_for(account, "price_m");
    store.reserve_pending_checkout(&victim).await.unwrap();

    let mut tx = db::user_tx(pool, attacker).await.unwrap();
    for sql in [
        "UPDATE app.pending_checkouts SET price_id = 'price_y' WHERE account_id = $1",
        "DELETE FROM app.pending_checkouts WHERE account_id = $1",
    ] {
        let changed = sqlx::query(sql)
            .bind(account)
            .execute(&mut *tx)
            .await
            .unwrap();
        assert_eq!(changed.rows_affected(), 0, "{sql}");
    }
    let planted = sqlx::query(
        "INSERT INTO app.pending_checkouts (account_id, attempt_id, price_id, expires_at)
         VALUES ($1, $2, 'price_y', now()) ON CONFLICT (account_id) DO NOTHING",
    )
    .bind(account)
    .bind(Uuid::new_v4())
    .execute(&mut *tx)
    .await;
    assert!(planted.is_err());
    drop(tx);

    let got = store
        .reserve_pending_checkout(&pending_for(account, "price_y"))
        .await
        .unwrap();
    assert_eq!(got.attempt_id, victim.attempt_id);
}

#[derive(Default)]
struct Sessions {
    by_key: HashMap<String, CheckoutSession>,
    expired: Vec<String>,
}

#[derive(Default)]
struct CheckoutStub(Mutex<Sessions>);

impl CheckoutStub {
    fn open_sessions(&self) -> usize {
        let sessions = self.0.lock().unwrap();
        sessions.by_key.len() - sessions.expired.len()
    }
}

#[async_trait]
impl CheckoutSessionCreator for CheckoutStub {
    async fn create_checkout_session(
        &self,
        request: CheckoutRequest,
    ) -> Result<CheckoutSession, PaymentError> {
        let mut sessions = self.0.lock().unwrap();
        let next = sessions.by_key.len() + 1;
        let session = sessions
            .by_key
            .entry(request.idempotency_key)
            .or_insert_with(|| CheckoutSession {
                id: format!("cs_{next}"),
                url: format!("https://stripe.test/cs_{next}"),
                status: CheckoutSessionStatus::Open,
                subscription_id: String::new(),
            });
        Ok(session.clone())
    }

    async fn fetch_checkout_session(
        &self,
        session_id: &str,
    ) -> Result<CheckoutSession, PaymentError> {
        let sessions = self.0.lock().unwrap();
        Ok(sessions
            .by_key
            .values()
            .find(|session| session.id == session_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn expire_checkout_session(&self, session_id: &str) -> Result<(), PaymentError> {
        self.0.lock().unwrap().expired.push(session_id.to_string());
        Ok(())
    }
}

struct NoPrices;

#[async_trait]
impl PriceFetcher for NoPrices {
    async fn fetch_price(&self, price_id: &str) -> anyhow::Result<Price> {
        anyhow::bail!("no price {price_id}")
    }
}

#[tokio::test]
async fn concurrent_checkouts_create_one_payable_session() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let account = support::account(pool).await;
    let checkout = Arc::new(CheckoutStub::default());
    let service = Arc::new(PaymentService::new(
        checkout.clone(),
        Arc::new(NoPrices),
        Arc::new(subscriptions(pool)),
        Arc::new(PostgresPurchaseStore::new(pool.clone())),
        None,
        MembershipPricing::default(),
    ));

    let mut attempts = tokio::task::JoinSet::new();
    for _ in 0..12 {
        let service = service.clone();
        attempts.spawn(async move {
            service
                .start_checkout(
                    account,
                    "price_m",
                    "subscription",
                    "",
                    "https://realtalk.test",
                )
                .await
        });
    }
    for outcome in attempts.join_all().await {
        assert!(
            matches!(outcome, Ok(_) | Err(PaymentError::CheckoutInProgress)),
            "{outcome:?}"
        );
    }

    assert_eq!(checkout.open_sessions(), 1);
}

#[tokio::test]
async fn purchases_insert_then_update() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = PostgresPurchaseStore::new(pool.clone());
    let account = support::account(pool).await;
    let pending = Purchase {
        id: Uuid::new_v4(),
        account_id: account,
        stripe_checkout_session_id: format!("cs_{}", Uuid::new_v4()),
        price_id: "price_once".into(),
        status: "unpaid".into(),
    };
    store.upsert_purchase(&pending).await.unwrap();
    let paid = Purchase {
        id: Uuid::new_v4(),
        status: "paid".into(),
        ..pending.clone()
    };
    store.upsert_purchase(&paid).await.unwrap();

    let mut tx = db::user_tx(pool, account).await.unwrap();
    let statuses: Vec<String> = sqlx::query_scalar(
        "SELECT status FROM app.purchases WHERE stripe_checkout_session_id = $1",
    )
    .bind(&pending.stripe_checkout_session_id)
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert_eq!(statuses, ["paid"]);
}
