use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, Method as HttpMethod, StatusCode as HttpStatus, Uri};
use chrono::DateTime;

use super::*;

#[derive(Clone)]
struct Sent {
    method: HttpMethod,
    path: String,
    headers: HeaderMap,
    body: String,
}

impl Sent {
    fn key(&self) -> &str {
        self.headers
            .get("idempotency-key")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }

    fn form(&self) -> Vec<(String, String)> {
        let mut pairs: Vec<(String, String)> = self
            .body
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap();
                (key.to_string(), value.to_string())
            })
            .collect();
        pairs.sort();
        pairs
    }

    fn has(&self, key: &str) -> bool {
        self.form().iter().any(|(name, _)| name == key)
    }
}

type Reply = (u16, &'static str, Option<&'static str>);

async fn scripted(replies: Vec<Reply>) -> (StripeCheckoutSessionCreator, Arc<Mutex<Vec<Sent>>>) {
    let sent: Arc<Mutex<Vec<Sent>>> = Arc::default();
    let recorded = sent.clone();
    let router = Router::new().fallback(
        move |method: HttpMethod, uri: Uri, headers: HeaderMap, body: Bytes| async move {
            let mut recorded = recorded.lock().unwrap();
            let reply = replies[recorded.len().min(replies.len() - 1)];
            recorded.push(Sent {
                method,
                path: uri.to_string(),
                headers,
                body: String::from_utf8(body.to_vec()).unwrap(),
            });
            let mut answer = HeaderMap::new();
            if let Some(retry) = reply.2 {
                answer.insert("stripe-should-retry", retry.parse().unwrap());
            }
            (HttpStatus::from_u16(reply.0).unwrap(), answer, reply.1)
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let config = Config {
        secret_key: "sk_test_local".into(),
        webhook_secret: "whsec".into(),
        base_url: "https://api.test".into(),
        membership_monthly_price_id: String::new(),
        membership_yearly_price_id: String::new(),
    };
    let creator =
        StripeCheckoutSessionCreator::with_api_base_url(&config, &format!("http://{address}"))
            .unwrap();
    (creator, sent)
}

fn ok(body: &'static str) -> Reply {
    (200, body, None)
}

const OPENED: &str = r#"{"id":"cs_2","url":"https://stripe.test/cs_2","status":"open"}"#;
const MISSING_CUSTOMER: &str = r#"{"error":{"type":"invalid_request_error","code":"resource_missing","param":"customer","message":"gone"}}"#;

fn request(customer: &str, mode: CheckoutMode) -> CheckoutRequest {
    CheckoutRequest {
        account_id: Uuid::nil(),
        price_id: "price_m".into(),
        mode,
        customer_id: customer.into(),
        idempotency_key: "checkout-abc".into(),
        return_base_url: String::new(),
        expires_at: None,
    }
}

#[test]
fn config_requires_all_settings() {
    let lookup = |missing: &'static str| {
        move |name: &str| {
            if name == missing {
                String::new()
            } else {
                " https://realtalk.test/ ".to_string()
            }
        }
    };
    let config = Config::from_lookup(lookup("")).unwrap();
    assert_eq!(config.base_url, "https://realtalk.test");
    for missing in ["STRIPE_SECRET_KEY", "STRIPE_WEBHOOK_SECRET", "BASE_URL"] {
        assert!(Config::from_lookup(lookup(missing)).is_err(), "{missing}");
    }
}

#[tokio::test]
async fn subscription_checkout_sends_exactly_the_go_parameters() {
    let (creator, sent) = scripted(vec![ok(OPENED)]).await;
    let mut wanted = request("cus_kept", CheckoutMode::Subscription);
    wanted.return_base_url = "https://realtalk.test/".into();
    wanted.expires_at = DateTime::from_timestamp(1_800_000_000, 0);

    let session = creator.create_checkout_session(wanted).await.unwrap();

    assert_eq!(session.id, "cs_2");
    assert_eq!(session.status, CheckoutSessionStatus::Open);
    let request = sent.lock().unwrap()[0].clone();
    assert_eq!(request.method, HttpMethod::POST);
    assert_eq!(request.path, "/v1/checkout/sessions");
    assert_eq!(request.key(), "checkout-abc");
    assert_eq!(request.headers["stripe-version"], "2026-02-25.clover");
    assert_eq!(request.headers["authorization"], "Bearer sk_test_local");
    assert_eq!(
        request.headers["content-type"],
        "application/x-www-form-urlencoded"
    );
    let account = "00000000-0000-0000-0000-000000000000";
    let expected: Vec<(String, String)> = [
        ("cancel_url", "https%3A%2F%2Frealtalk.test%2Fbilling%2Fcancel"),
        ("client_reference_id", account),
        ("customer", "cus_kept"),
        ("expires_at", "1800000000"),
        ("line_items[0][price]", "price_m"),
        ("line_items[0][quantity]", "1"),
        ("metadata[account_id]", account),
        ("metadata[price_id]", "price_m"),
        ("mode", "subscription"),
        ("subscription_data[metadata][account_id]", account),
        ("subscription_data[metadata][price_id]", "price_m"),
        (
            "success_url",
            "https%3A%2F%2Frealtalk.test%2Fbilling%2Fsuccess%3Fsession_id%3D%7BCHECKOUT_SESSION_ID%7D",
        ),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect();
    assert_eq!(request.form(), expected);
}

#[tokio::test]
async fn a_first_time_one_off_buyer_sends_no_customer_expiry_or_subscription_data() {
    let (creator, sent) = scripted(vec![ok(OPENED)]).await;
    creator
        .create_checkout_session(request("", CheckoutMode::Payment))
        .await
        .unwrap();
    let request = sent.lock().unwrap()[0].clone();
    assert!(!request.has("customer"));
    assert!(!request.has("expires_at"));
    assert!(!request.has("subscription_data[metadata][account_id]"));
    assert!(
        request
            .body
            .contains("cancel_url=https%3A%2F%2Fapi.test%2Fbilling%2Fcancel")
    );
}

#[tokio::test]
async fn ad_top_ups_send_exactly_the_go_parameters() {
    let (creator, sent) = scripted(vec![ok(OPENED)]).await;
    let url = creator
        .create_ad_top_up_session(Uuid::nil(), 5000, "https://realtalk.test", "key-1")
        .await
        .unwrap();
    assert_eq!(url, "https://stripe.test/cs_2");
    let request = sent.lock().unwrap()[0].clone();
    assert_eq!(request.key(), "key-1");
    let account = "00000000-0000-0000-0000-000000000000";
    let expected: Vec<(String, String)> = [
        ("cancel_url", "https%3A%2F%2Frealtalk.test%2Fads"),
        ("client_reference_id", account),
        ("line_items[0][price_data][currency]", "usd"),
        (
            "line_items[0][price_data][product_data][name]",
            "RealTalk+ad+credit",
        ),
        ("line_items[0][price_data][unit_amount]", "5000"),
        ("line_items[0][quantity]", "1"),
        ("metadata[account_id]", account),
        ("metadata[kind]", "ad_topup"),
        ("mode", "payment"),
        (
            "success_url",
            "https%3A%2F%2Frealtalk.test%2Fads%3Ftopup%3Dsuccess",
        ),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect();
    assert_eq!(request.form(), expected);
}

#[tokio::test]
async fn a_key_in_use_means_checkout_in_progress_without_retrying() {
    let (creator, sent) = scripted(vec![(
        409,
        r#"{"error":{"type":"invalid_request_error","code":"idempotency_key_in_use","message":"in use"}}"#,
        Some("true"),
    )])
    .await;
    let error = creator
        .create_checkout_session(request("", CheckoutMode::Subscription))
        .await
        .unwrap_err();
    assert!(matches!(error, PaymentError::CheckoutInProgress));
    assert_eq!(sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_deleted_customer_starts_over_once_with_a_new_key() {
    let (creator, sent) = scripted(vec![(400, MISSING_CUSTOMER, None), ok(OPENED)]).await;
    let session = creator
        .create_checkout_session(request("cus_gone", CheckoutMode::Subscription))
        .await
        .unwrap();
    assert_eq!(session.id, "cs_2");
    let sent = sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert!(!sent[1].has("customer"));
    assert_eq!(sent[1].key(), "checkout-abc-new-customer");

    let (creator, sent) = scripted(vec![(400, MISSING_CUSTOMER, None)]).await;
    assert!(
        creator
            .create_checkout_session(request("cus_gone", CheckoutMode::Subscription))
            .await
            .is_err()
    );
    assert_eq!(sent.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_missing_price_is_not_retried() {
    let (creator, sent) = scripted(vec![(
        400,
        r#"{"error":{"code":"resource_missing","param":"line_items[0][price]"}}"#,
        None,
    )])
    .await;
    assert!(
        creator
            .create_checkout_session(request("cus_kept", CheckoutMode::Subscription))
            .await
            .is_err()
    );
    assert_eq!(sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn fetching_reads_the_subscription_and_treats_unknown_sessions_as_expired() {
    let (creator, sent) = scripted(vec![ok(
        r#"{"id":"cs_1","status":"complete","subscription":"sub_9","url":null}"#,
    )])
    .await;
    let session = creator.fetch_checkout_session("cs_1").await.unwrap();
    assert_eq!(session.status, CheckoutSessionStatus::Complete);
    assert_eq!(session.subscription_id, "sub_9");
    let request = sent.lock().unwrap()[0].clone();
    assert_eq!(request.method, HttpMethod::GET);
    assert_eq!(request.path, "/v1/checkout/sessions/cs_1");
    assert_eq!(request.key(), "");

    let (creator, _) = scripted(vec![(
        404,
        r#"{"error":{"code":"resource_missing","message":"no such session"}}"#,
        None,
    )])
    .await;
    let session = creator.fetch_checkout_session("cs_gone").await.unwrap();
    assert_eq!(session.status, CheckoutSessionStatus::Expired);
}

#[tokio::test]
async fn expire_portal_and_price_use_the_stripe_paths() {
    let (creator, sent) = scripted(vec![ok(r#"{"id":"cs_1","status":"expired"}"#)]).await;
    creator.expire_checkout_session("cs_1").await.unwrap();
    let request = sent.lock().unwrap()[0].clone();
    assert_eq!(request.path, "/v1/checkout/sessions/cs_1/expire");
    assert!(!request.key().is_empty());

    let (creator, sent) = scripted(vec![ok(r#"{"url":"https://billing.stripe.test/s"}"#)]).await;
    let url = creator
        .create_portal_session("cus_1", "https://realtalk.test/me/settings/billing")
        .await
        .unwrap();
    assert_eq!(url, "https://billing.stripe.test/s");
    let request = sent.lock().unwrap()[0].clone();
    assert_eq!(request.path, "/v1/billing_portal/sessions");
    assert_eq!(
        request.body,
        "customer=cus_1&return_url=https%3A%2F%2Frealtalk.test%2Fme%2Fsettings%2Fbilling"
    );
    assert!(!request.key().is_empty());

    let (creator, sent) = scripted(vec![ok(
        r#"{"id":"price_m","unit_amount":1200,"currency":"usd","recurring":{"interval":"month"}}"#,
    )])
    .await;
    let price = creator.fetch_price("price_m").await.unwrap();
    assert_eq!(
        (price.unit_amount, price.interval.as_str()),
        (1200, "month")
    );
    assert_eq!(sent.lock().unwrap()[0].path, "/v1/prices/price_m");
}

#[tokio::test]
async fn unreadable_failures_are_retried_twice_with_the_same_key() {
    let (creator, sent) = scripted(vec![(502, "<html>", None)]).await;
    assert!(creator.expire_checkout_session("cs_1").await.is_err());
    let sent = sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|request| request.key() == sent[0].key()));
}

#[tokio::test]
async fn only_lock_timeouts_are_retried_among_stripe_errors() {
    let (creator, sent) = scripted(vec![
        (429, r#"{"error":{"code":"lock_timeout"}}"#, None),
        ok(OPENED),
    ])
    .await;
    assert!(creator.fetch_checkout_session("cs_2").await.is_ok());
    assert_eq!(sent.lock().unwrap().len(), 2);

    let (creator, sent) = scripted(vec![(500, r#"{"error":{"type":"api_error"}}"#, None)]).await;
    assert!(creator.fetch_checkout_session("cs_2").await.is_err());
    assert_eq!(sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_oversized_idempotency_key_is_never_sent() {
    let (creator, sent) = scripted(vec![ok(OPENED)]).await;
    let mut wanted = request("", CheckoutMode::Payment);
    wanted.idempotency_key = "k".repeat(256);
    assert!(creator.create_checkout_session(wanted).await.is_err());
    assert!(sent.lock().unwrap().is_empty());
}

#[test]
fn retry_delays_stay_within_the_stripe_bounds() {
    for retry in 0..8 {
        let delay = retry_delay(retry).as_millis();
        assert!((500..=5000).contains(&delay), "{delay}");
    }
}
