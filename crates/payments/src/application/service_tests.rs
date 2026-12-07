use std::collections::HashMap;
use std::sync::Mutex;

use chrono::TimeZone;

use super::*;
use crate::application::{PendingCheckoutStore, SubscriptionReader};
use crate::domain::CheckoutSession;

type Hook = Box<dyn Fn(&CheckoutStub, &str) + Send + Sync>;

#[derive(Default)]
struct CheckoutState {
    requests: Vec<CheckoutRequest>,
    sessions: HashMap<String, CheckoutSession>,
    by_key: HashMap<String, String>,
    expired: Vec<String>,
    create_error: Option<fn() -> PaymentError>,
    fetch_fails: bool,
    expire_fails: bool,
}

#[derive(Default)]
struct CheckoutStub {
    url: String,
    state: Mutex<CheckoutState>,
    before_send: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    before_expire: Mutex<Option<Hook>>,
}

impl CheckoutStub {
    fn complete(&self, session_id: &str, subscription_id: &str) {
        let mut state = self.state.lock().unwrap();
        let session = state.sessions.get_mut(session_id).unwrap();
        session.status = CheckoutSessionStatus::Complete;
        session.subscription_id = subscription_id.into();
    }

    fn open_sessions(&self) -> usize {
        self.state
            .lock()
            .unwrap()
            .sessions
            .values()
            .filter(|session| session.status == CheckoutSessionStatus::Open)
            .count()
    }

    fn requests(&self) -> Vec<CheckoutRequest> {
        self.state.lock().unwrap().requests.clone()
    }
}

#[async_trait]
impl CheckoutSessionCreator for CheckoutStub {
    async fn create_checkout_session(
        &self,
        request: CheckoutRequest,
    ) -> Result<CheckoutSession, PaymentError> {
        if let Some(hook) = self.before_send.lock().unwrap().as_ref() {
            hook();
        }
        tokio::task::yield_now().await;
        let mut state = self.state.lock().unwrap();
        state.requests.push(request.clone());
        if let Some(error) = state.create_error {
            return Err(error());
        }
        if let Some(id) = state.by_key.get(&request.idempotency_key) {
            return Ok(state.sessions[id].clone());
        }
        let id = format!("cs_{}", state.sessions.len() + 1);
        let url = if self.url.is_empty() {
            format!("https://stripe.test/{id}")
        } else {
            self.url.clone()
        };
        let session = CheckoutSession {
            id: id.clone(),
            url,
            status: CheckoutSessionStatus::Open,
            subscription_id: String::new(),
        };
        state.sessions.insert(id.clone(), session.clone());
        state.by_key.insert(request.idempotency_key, id);
        Ok(session)
    }

    async fn fetch_checkout_session(
        &self,
        session_id: &str,
    ) -> Result<CheckoutSession, PaymentError> {
        tokio::task::yield_now().await;
        let state = self.state.lock().unwrap();
        if state.fetch_fails {
            return Err(anyhow::anyhow!("stripe down").into());
        }
        Ok(state.sessions.get(session_id).cloned().unwrap_or_default())
    }

    async fn expire_checkout_session(&self, session_id: &str) -> Result<(), PaymentError> {
        if let Some(hook) = self.before_expire.lock().unwrap().as_ref() {
            hook(self, session_id);
        }
        let mut state = self.state.lock().unwrap();
        if state.expire_fails {
            return Err(anyhow::anyhow!("stripe down").into());
        }
        let Some(session) = state
            .sessions
            .get_mut(session_id)
            .filter(|session| session.status == CheckoutSessionStatus::Open)
        else {
            return Err(anyhow::anyhow!("session is not open").into());
        };
        session.status = CheckoutSessionStatus::Expired;
        state.expired.push(session_id.into());
        Ok(())
    }
}

#[derive(Default)]
struct StoreState {
    upserted: Option<Subscription>,
    current: Option<Subscription>,
    read_fails: bool,
    found: HashMap<String, Subscription>,
    pending: HashMap<Uuid, PendingCheckout>,
    save_fails: bool,
}

#[derive(Default)]
struct StoreStub(Mutex<StoreState>);

#[async_trait]
impl SubscriptionReader for StoreStub {
    async fn current_subscription(&self, _: Uuid) -> Result<Option<Subscription>, PaymentError> {
        let state = self.0.lock().unwrap();
        if state.read_fails {
            return Err(anyhow::anyhow!("database down").into());
        }
        Ok(state.current.clone())
    }
}

#[async_trait]
impl PendingCheckoutStore for StoreStub {
    async fn reserve_pending_checkout(
        &self,
        proposed: &PendingCheckout,
    ) -> Result<PendingCheckout, PaymentError> {
        let mut state = self.0.lock().unwrap();
        Ok(state
            .pending
            .entry(proposed.account_id)
            .or_insert_with(|| proposed.clone())
            .clone())
    }

    async fn replace_pending_checkout(
        &self,
        stale_attempt_id: Uuid,
        next: &PendingCheckout,
    ) -> Result<bool, PaymentError> {
        let mut state = self.0.lock().unwrap();
        match state.pending.get_mut(&next.account_id) {
            Some(pending) if pending.attempt_id == stale_attempt_id => {
                *pending = next.clone();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn save_checkout_session(
        &self,
        account_id: Uuid,
        attempt_id: Uuid,
        session_id: &str,
    ) -> Result<bool, PaymentError> {
        let mut state = self.0.lock().unwrap();
        if state.save_fails {
            return Err(anyhow::anyhow!("database down").into());
        }
        match state.pending.get_mut(&account_id) {
            Some(pending) if pending.attempt_id == attempt_id => {
                pending.session_id = session_id.into();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn release_pending_checkout(
        &self,
        account_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<(), PaymentError> {
        let mut state = self.0.lock().unwrap();
        if state
            .pending
            .get(&account_id)
            .is_some_and(|p| p.attempt_id == attempt_id && p.session_id.is_empty())
        {
            state.pending.remove(&account_id);
        }
        Ok(())
    }
}

#[async_trait]
impl SubscriptionStore for StoreStub {
    async fn upsert_subscription(&self, subscription: &Subscription) -> Result<(), PaymentError> {
        self.0.lock().unwrap().upserted = Some(subscription.clone());
        Ok(())
    }

    async fn find_subscription(
        &self,
        _: Uuid,
        stripe_subscription_id: &str,
    ) -> Result<Option<Subscription>, PaymentError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .found
            .get(stripe_subscription_id)
            .cloned())
    }
}

#[derive(Default)]
struct PurchaseStub(Mutex<Option<Purchase>>);

#[async_trait]
impl PurchaseStore for PurchaseStub {
    async fn upsert_purchase(&self, purchase: &Purchase) -> Result<(), PaymentError> {
        *self.0.lock().unwrap() = Some(purchase.clone());
        Ok(())
    }
}

struct PriceStub;

#[async_trait]
impl PriceFetcher for PriceStub {
    async fn fetch_price(&self, price_id: &str) -> anyhow::Result<Price> {
        let amount = if price_id == "price_yearly" {
            12000
        } else {
            1200
        };
        Ok(Price {
            id: price_id.into(),
            unit_amount: amount,
            currency: "usd".into(),
            interval: "month".into(),
        })
    }
}

#[derive(Default)]
struct EmailStub(Mutex<Vec<(String, String)>>);

#[async_trait]
impl EmailSender for EmailStub {
    async fn send_email(&self, to: &str, subject: &str, _: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().push((to.into(), subject.into()));
        anyhow::bail!("mail outage")
    }
}

#[derive(Default)]
struct CreditStub(Mutex<Vec<(Uuid, String, i64)>>);

#[async_trait]
impl AdTopUpCreditor for CreditStub {
    async fn credit_top_up(
        &self,
        account_id: Uuid,
        session_id: &str,
        amount_cents: i64,
    ) -> anyhow::Result<()> {
        self.0
            .lock()
            .unwrap()
            .push((account_id, session_id.into(), amount_cents));
        Ok(())
    }
}

struct Fixture {
    service: PaymentService,
    checkout: Arc<CheckoutStub>,
    store: Arc<StoreStub>,
    purchases: Arc<PurchaseStub>,
    email: Arc<EmailStub>,
    account: Uuid,
    clock: Arc<Mutex<DateTime<Utc>>>,
}

fn fixture_with(membership: MembershipPricing, url: &str) -> Fixture {
    let checkout = Arc::new(CheckoutStub {
        url: url.into(),
        ..Default::default()
    });
    let store = Arc::new(StoreStub::default());
    let purchases = Arc::new(PurchaseStub::default());
    let email = Arc::new(EmailStub::default());
    let clock = Arc::new(Mutex::new(
        Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap(),
    ));
    let mut service = PaymentService::new(
        checkout.clone(),
        Arc::new(PriceStub),
        store.clone(),
        purchases.clone(),
        Some(email.clone()),
        membership,
    );
    let now = clock.clone();
    service.now = Box::new(move || *now.lock().unwrap());
    Fixture {
        service,
        checkout,
        store,
        purchases,
        email,
        account: Uuid::new_v4(),
        clock,
    }
}

fn fixture() -> Fixture {
    fixture_with(MembershipPricing::default(), "")
}

fn pricing() -> MembershipPricing {
    MembershipPricing {
        monthly_price_id: "price_monthly".into(),
        yearly_price_id: "price_yearly".into(),
    }
}

impl Fixture {
    async fn subscribe(&self, price_id: &str) -> Result<String, PaymentError> {
        self.service
            .start_checkout(
                self.account,
                price_id,
                "subscription",
                "",
                "https://realtalk.test",
            )
            .await
    }

    async fn pay(&self, price_id: &str, key: &str) -> Result<String, PaymentError> {
        self.service
            .start_checkout(self.account, price_id, "payment", key, "")
            .await
    }

    fn set_current(&self, status: &str, customer: &str) {
        self.store.0.lock().unwrap().current = Some(Subscription {
            status: status.into(),
            stripe_customer_id: customer.into(),
            ..Subscription::default()
        });
    }

    fn hold(&self, price_id: &str, remaining: TimeDelta) -> PendingCheckout {
        let pending = PendingCheckout {
            account_id: self.account,
            attempt_id: Uuid::new_v4(),
            price_id: price_id.into(),
            customer_id: String::new(),
            return_base_url: "https://realtalk.test".into(),
            session_id: String::new(),
            expires_at: *self.clock.lock().unwrap() + remaining,
        };
        self.store
            .0
            .lock()
            .unwrap()
            .pending
            .insert(self.account, pending.clone());
        pending
    }

    async fn deliver(&self, kind: &str, raw: String, created: i64) -> Result<(), PaymentError> {
        self.service
            .handle_webhook_event(WebhookEvent {
                kind: kind.into(),
                raw: raw.into_bytes(),
                created_at: DateTime::from_timestamp(created, 0).unwrap(),
            })
            .await
    }

    fn upserted(&self) -> Subscription {
        self.store.0.lock().unwrap().upserted.clone().unwrap()
    }
}

#[tokio::test]
async fn invalid_checkout_input_is_rejected_with_go_messages() {
    let setup = fixture_with(pricing(), "");
    for (price, mode, message) in [
        (
            "",
            "payment",
            "invalid checkout request: price_id is required",
        ),
        (
            "price_1",
            "setup",
            r#"invalid checkout request: mode must be "payment" or "subscription""#,
        ),
        (
            "price_other",
            "subscription",
            "invalid checkout request: price_id is not an offered subscription price",
        ),
    ] {
        let error = setup
            .service
            .start_checkout(setup.account, price, mode, "", "")
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), message);
    }
    assert!(setup.subscribe("price_yearly").await.is_ok());
    assert!(setup.pay("price_other", "").await.is_ok());
}

#[tokio::test]
async fn one_time_payments_use_the_caller_key_or_make_one() {
    let setup = fixture_with(MembershipPricing::default(), "https://stripe.test/cs");
    assert_eq!(
        setup.pay("price_123", "").await.unwrap(),
        "https://stripe.test/cs"
    );
    setup.pay("price_123", "client-key-1").await.unwrap();
    let requests = setup.checkout.requests();
    assert!(Uuid::parse_str(&requests[0].idempotency_key).is_ok());
    assert_eq!(requests[1].idempotency_key, "client-key-1");
    assert_eq!(requests[0].expires_at, None);
}

#[tokio::test]
async fn membership_prices_are_fetched_only_when_configured() {
    let prices = fixture_with(pricing(), "")
        .service
        .membership_prices()
        .await
        .unwrap();
    assert_eq!(prices.monthly.unwrap().unit_amount, 1200);
    assert_eq!(prices.yearly.unwrap().unit_amount, 12000);
    let empty = fixture().service.membership_prices().await.unwrap();
    assert!(empty.monthly.is_none() && empty.yearly.is_none());
}

fn completed(mode: &str, account: &str) -> String {
    format!(
        r#"{{"id":"cs_test_1","mode":"{mode}","payment_status":"paid",
        "metadata":{{"account_id":"{account}","price_id":"price_123"}},
        "customer":{{"id":"cus_123","object":"customer"}},
        "subscription":{{"id":"sub_123","object":"subscription"}},
        "customer_details":{{"email":"buyer@example.com"}}}}"#
    )
}

#[tokio::test]
async fn completed_checkouts_are_persisted_and_confirmed_even_when_mail_fails() {
    let setup = fixture();
    let account = setup.account.to_string();
    setup
        .deliver(
            "checkout.session.completed",
            completed("subscription", &account),
            0,
        )
        .await
        .unwrap();
    let stored = setup.upserted();
    assert_eq!(stored.account_id, setup.account);
    assert_eq!(stored.stripe_customer_id, "cus_123");
    assert_eq!(stored.stripe_subscription_id, "sub_123");
    assert_eq!(setup.email.0.lock().unwrap()[0].0, "buyer@example.com");

    setup
        .deliver(
            "checkout.session.completed",
            completed("payment", &account),
            0,
        )
        .await
        .unwrap();
    let purchase = setup.purchases.0.lock().unwrap().clone().unwrap();
    assert_eq!(purchase.stripe_checkout_session_id, "cs_test_1");
    assert_eq!(purchase.status, "paid");

    assert!(
        setup
            .deliver("checkout.session.completed", completed("payment", ""), 0)
            .await
            .is_err()
    );
    assert!(
        setup
            .deliver("checkout.session.completed", "null".into(), 0)
            .await
            .is_err()
    );
    setup
        .deliver("charge.refunded", "{}".into(), 0)
        .await
        .unwrap();
}

fn top_up(account: Uuid, payment_status: &str) -> String {
    format!(
        r#"{{"id":"cs_ad_1","object":"checkout.session","mode":"payment",
        "payment_status":"{payment_status}","amount_total":5000,
        "metadata":{{"account_id":"{account}","kind":"ad_topup"}}}}"#
    )
}

#[tokio::test]
async fn ad_top_ups_credit_only_paid_sessions_and_skip_purchases() {
    let mut setup = fixture();
    let raw = top_up(setup.account, "paid");
    assert!(
        setup
            .deliver("checkout.session.completed", raw.clone(), 0)
            .await
            .is_err()
    );
    let credits = Arc::new(CreditStub::default());
    setup.service.ad_top_ups = Some(credits.clone());
    setup
        .deliver(
            "checkout.session.completed",
            top_up(setup.account, "unpaid"),
            0,
        )
        .await
        .unwrap();
    assert!(credits.0.lock().unwrap().is_empty());
    setup
        .deliver("checkout.session.completed", raw, 0)
        .await
        .unwrap();
    assert_eq!(
        *credits.0.lock().unwrap(),
        vec![(setup.account, "cs_ad_1".to_string(), 5000)]
    );
    assert!(setup.purchases.0.lock().unwrap().is_none());
    assert!(setup.email.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn non_terminal_subscriptions_refuse_a_second_checkout() {
    for (status, needs_attention) in [
        ("active", false),
        ("trialing", false),
        ("past_due", false),
        ("unpaid", true),
        ("paused", true),
        ("incomplete", true),
        ("some_future_status", true),
    ] {
        let setup = fixture();
        setup.set_current(status, "cus_1");
        let error = setup.subscribe("price_m").await.unwrap_err();
        match error {
            PaymentError::SubscriptionNeedsAttention => assert!(needs_attention, "{status}"),
            PaymentError::AlreadySubscribed => assert!(!needs_attention, "{status}"),
            other => panic!("{other}"),
        }
        assert!(setup.checkout.requests().is_empty());
    }
}

#[tokio::test]
async fn the_stripe_customer_is_reused() {
    for status in ["canceled", "incomplete_expired"] {
        let setup = fixture();
        setup.set_current(status, "cus_kept");
        setup.subscribe("price_m").await.unwrap();
        assert_eq!(setup.checkout.requests()[0].customer_id, "cus_kept");
    }
    let setup = fixture();
    setup.set_current("active", "cus_kept");
    setup.pay("price_once", "").await.unwrap();
    assert_eq!(setup.checkout.requests()[0].customer_id, "cus_kept");
    assert!(setup.store.0.lock().unwrap().pending.is_empty());
}

#[tokio::test]
async fn unreadable_billing_state_creates_nothing() {
    let setup = fixture();
    setup.store.0.lock().unwrap().read_fails = true;
    assert!(setup.subscribe("price_m").await.is_err());
    assert!(setup.checkout.requests().is_empty());
}

#[tokio::test]
async fn a_repeated_checkout_returns_the_same_session() {
    let setup = fixture();
    let first = setup.subscribe("price_m").await.unwrap();
    let second = setup.subscribe("price_m").await.unwrap();
    assert_eq!(first, second);
    assert_eq!(setup.checkout.open_sessions(), 1);
    let request = &setup.checkout.requests()[0];
    assert!(request.idempotency_key.starts_with("checkout-"));
    assert_eq!(
        request.expires_at,
        Some(Utc.with_ymd_and_hms(2026, 3, 1, 13, 0, 0).unwrap())
    );
}

#[tokio::test]
async fn switching_price_expires_the_earlier_session() {
    let setup = fixture();
    let monthly = setup.subscribe("price_m").await.unwrap();
    let yearly = setup.subscribe("price_y").await.unwrap();
    assert_ne!(monthly, yearly);
    assert_eq!(setup.checkout.state.lock().unwrap().expired, vec!["cs_1"]);
    assert_eq!(setup.checkout.open_sessions(), 1);
}

#[tokio::test]
async fn a_session_that_cannot_be_expired_stops_the_switch() {
    let setup = fixture();
    setup.subscribe("price_m").await.unwrap();
    setup.checkout.state.lock().unwrap().expire_fails = true;
    assert!(matches!(
        setup.subscribe("price_y").await,
        Err(PaymentError::Other(_))
    ));
    assert_eq!(setup.checkout.requests().len(), 1);
}

#[tokio::test]
async fn losing_the_race_to_expire_asks_for_a_retry() {
    let setup = fixture();
    setup.subscribe("price_m").await.unwrap();
    *setup.checkout.before_expire.lock().unwrap() =
        Some(Box::new(|stub, id| stub.complete(id, "sub_new")));
    assert!(matches!(
        setup.subscribe("price_y").await,
        Err(PaymentError::CheckoutInProgress)
    ));
    assert_eq!(setup.checkout.requests().len(), 1);
    assert!(matches!(
        setup.subscribe("price_y").await,
        Err(PaymentError::AlreadySubscribed)
    ));
}

#[tokio::test]
async fn a_paid_checkout_blocks_a_second_charge_before_its_webhook() {
    for price in ["price_m", "price_y"] {
        let setup = fixture();
        setup.subscribe("price_m").await.unwrap();
        setup.checkout.complete("cs_1", "sub_new");
        *setup.clock.lock().unwrap() += TimeDelta::hours(72);
        assert!(matches!(
            setup.subscribe(price).await,
            Err(PaymentError::AlreadySubscribed)
        ));
        assert_eq!(setup.checkout.requests().len(), 1);
    }
}

#[tokio::test]
async fn resubscribing_after_cancellation_starts_a_new_session() {
    let setup = fixture();
    let first = setup.subscribe("price_m").await.unwrap();
    setup.checkout.complete("cs_1", "sub_old");
    setup.set_current("canceled", "cus_1");
    let cancelled = setup.store.0.lock().unwrap().current.clone().unwrap();
    setup
        .store
        .0
        .lock()
        .unwrap()
        .found
        .insert("sub_old".into(), cancelled);
    let second = setup.subscribe("price_m").await.unwrap();
    assert_ne!(first, second);
    assert_eq!(setup.checkout.requests()[1].customer_id, "cus_1");
}

#[tokio::test]
async fn expired_sessions_are_replaced_and_unreadable_ones_are_not() {
    let setup = fixture();
    let first = setup.subscribe("price_m").await.unwrap();
    setup
        .checkout
        .expire_checkout_session("cs_1")
        .await
        .unwrap();
    assert_ne!(first, setup.subscribe("price_m").await.unwrap());

    setup.checkout.state.lock().unwrap().fetch_fails = true;
    assert!(setup.subscribe("price_m").await.is_err());
    assert_eq!(setup.checkout.requests().len(), 2);
}

#[tokio::test]
async fn a_failed_stripe_call_releases_the_slot() {
    let setup = fixture();
    setup.checkout.state.lock().unwrap().create_error =
        Some(|| anyhow::anyhow!("stripe down").into());
    assert!(setup.subscribe("price_m").await.is_err());
    setup.checkout.state.lock().unwrap().create_error = None;
    setup.subscribe("price_y").await.unwrap();
}

#[tokio::test]
async fn an_unsaved_session_is_never_handed_out() {
    let setup = fixture();
    setup.store.0.lock().unwrap().save_fails = true;
    assert!(setup.subscribe("price_m").await.is_err());
    assert!(setup.store.0.lock().unwrap().pending.is_empty());
}

#[tokio::test]
async fn abandoned_attempts_are_retried_or_replaced_by_remaining_time() {
    let setup = fixture();
    let abandoned = setup.hold("price_m", TimeDelta::minutes(45));
    setup.subscribe("price_m").await.unwrap();
    let request = &setup.checkout.requests()[0];
    assert_eq!(
        request.idempotency_key,
        format!("checkout-{}", abandoned.attempt_id)
    );
    assert_eq!(request.expires_at, Some(abandoned.expires_at));

    let setup = fixture();
    let abandoned = setup.hold("price_m", TimeDelta::minutes(29));
    setup.subscribe("price_y").await.unwrap();
    let request = &setup.checkout.requests()[0];
    assert_ne!(
        request.idempotency_key,
        format!("checkout-{}", abandoned.attempt_id)
    );
    assert_eq!(
        request.expires_at,
        Some(*setup.clock.lock().unwrap() + TimeDelta::hours(1))
    );
}

#[tokio::test]
async fn another_checkout_in_flight_keeps_its_slot() {
    let setup = fixture();
    setup.hold("price_m", TimeDelta::hours(1));
    assert!(matches!(
        setup.subscribe("price_y").await,
        Err(PaymentError::CheckoutInProgress)
    ));
    assert!(setup.checkout.requests().is_empty());

    let setup = fixture();
    setup.checkout.state.lock().unwrap().create_error = Some(|| PaymentError::CheckoutInProgress);
    assert!(matches!(
        setup.subscribe("price_m").await,
        Err(PaymentError::CheckoutInProgress)
    ));
    assert_eq!(setup.store.0.lock().unwrap().pending.len(), 1);
}

#[tokio::test]
async fn a_session_for_a_replaced_attempt_is_expired() {
    let setup = fixture();
    let store = setup.store.clone();
    let account = setup.account;
    *setup.checkout.before_send.lock().unwrap() = Some(Box::new(move || {
        store
            .0
            .lock()
            .unwrap()
            .pending
            .get_mut(&account)
            .unwrap()
            .attempt_id = Uuid::new_v4();
    }));
    assert!(matches!(
        setup.subscribe("price_m").await,
        Err(PaymentError::CheckoutInProgress)
    ));
    assert_eq!(setup.checkout.open_sessions(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_checkouts_never_leave_two_payable_sessions() {
    let setup = Arc::new(fixture());
    let tasks: Vec<_> = (0..40)
        .map(|index| {
            let setup = setup.clone();
            tokio::spawn(async move {
                setup
                    .subscribe(["price_m", "price_y"][index % 2])
                    .await
                    .map(|_| ())
            })
        })
        .collect();
    for task in tasks {
        if let Err(error) = task.await.unwrap() {
            assert!(matches!(error, PaymentError::CheckoutInProgress), "{error}");
        }
    }
    assert!(setup.checkout.open_sessions() <= 1);
}

fn changed(account: Uuid, status: &str, extra: &str) -> String {
    format!(
        r#"{{"id":"sub_123","status":"{status}","customer":"cus_123",
        "metadata":{{"account_id":"{account}","price_id":"price_from_metadata"}}{extra}}}"#
    )
}

async fn handled(extra: &str) -> Subscription {
    let setup = fixture();
    setup
        .deliver(
            "customer.subscription.updated",
            changed(setup.account, "active", extra),
            100,
        )
        .await
        .unwrap();
    setup.upserted()
}

#[tokio::test]
async fn the_item_price_wins_over_checkout_metadata() {
    for (extra, expected) in [
        (
            r#","items":{"data":[{"price":{"id":"price_switched"}}]}"#,
            "price_switched",
        ),
        (
            r#","items":{"data":[{"price":"price_switched"}]}"#,
            "price_switched",
        ),
        ("", "price_from_metadata"),
        (r#","items":{"data":[]}"#, "price_from_metadata"),
        (r#","items":{"data":[{}]}"#, "price_from_metadata"),
        (r#","items":{"data":[null]}"#, "price_from_metadata"),
        (
            r#","items":{"data":[{"price":{"id":""}}]}"#,
            "price_from_metadata",
        ),
    ] {
        assert_eq!(handled(extra).await.price_id, expected, "{extra}");
    }
}

#[tokio::test]
async fn period_end_and_cancellation_are_read() {
    assert_eq!(
        handled(r#","items":{"data":[{}]}"#)
            .await
            .current_period_end,
        None
    );
    assert_eq!(
        handled(r#","items":{"data":[{"current_period_end":1700000000}]}"#)
            .await
            .current_period_end,
        DateTime::from_timestamp(1_700_000_000, 0)
    );
    let cancelling = handled(r#","cancel_at_period_end":true,"cancel_at":1800000000"#).await;
    assert!(cancelling.cancel_at_period_end);
    assert_eq!(
        cancelling.cancel_at,
        DateTime::from_timestamp(1_800_000_000, 0)
    );
    let resumed = handled(r#","cancel_at_period_end":false,"cancel_at":null"#).await;
    assert!(!resumed.cancel_at_period_end);
    assert_eq!(resumed.cancel_at, None);
}

#[tokio::test]
async fn subscription_events_carry_the_event_time() {
    for kind in [
        "customer.subscription.created",
        "customer.subscription.updated",
        "customer.subscription.deleted",
    ] {
        let setup = fixture();
        setup
            .deliver(kind, changed(setup.account, "canceled", ""), 1_750_000_000)
            .await
            .unwrap();
        assert_eq!(
            setup.upserted().event_at,
            DateTime::from_timestamp(1_750_000_000, 0)
        );
    }
}

#[tokio::test]
async fn checkout_completion_is_only_a_provisional_snapshot() {
    for (payment_status, expected) in [
        ("paid", "active"),
        ("no_payment_required", "active"),
        ("unpaid", "incomplete"),
    ] {
        let setup = fixture();
        let raw = format!(
            r#"{{"id":"cs_1","mode":"subscription","payment_status":"{payment_status}",
            "metadata":{{"account_id":"{}","price_id":"price_123"}},
            "customer":"cus_123","subscription":"sub_123"}}"#,
            setup.account
        );
        setup
            .deliver("checkout.session.completed", raw, 9_999_999_999)
            .await
            .unwrap();
        let stored = setup.upserted();
        assert_eq!(stored.status, expected);
        assert_eq!(stored.event_at, None);
        assert_eq!(stored.price_id, "price_123");
    }
    let setup = fixture();
    let raw = format!(
        r#"{{"id":"cs_1","mode":"subscription","payment_status":"paid",
        "metadata":{{"account_id":"{}","price_id":"price_stale"}},"customer":"cus_123",
        "subscription":{{"id":"sub_123","items":{{"data":[{{"price":{{"id":"price_item"}}}}]}}}}}}"#,
        setup.account
    );
    setup
        .deliver("checkout.session.completed", raw, 0)
        .await
        .unwrap();
    assert_eq!(setup.upserted().price_id, "price_item");
}
