use std::sync::Mutex;

use async_trait::async_trait;
use axum::body::to_bytes;
use axum::http::Request;
use chrono::TimeZone;
use rt_core::accounts::Identity;
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use crate::domain::MembershipPrices;
use crate::integration::stripe::STRIPE_API_VERSION;
use crate::integration::webhook::sign;

type Conflict = (fn() -> PaymentError, &'static str);

#[derive(Default)]
struct Stub {
    checkout_error: Option<fn() -> PaymentError>,
    webhook_fails: bool,
    events: Mutex<Vec<WebhookEvent>>,
    checkouts: Mutex<Vec<(String, String, String, String)>>,
}

#[async_trait]
impl CheckoutService for Stub {
    async fn start_checkout(
        &self,
        _: Uuid,
        price_id: &str,
        mode: &str,
        idempotency_key: &str,
        return_base_url: &str,
    ) -> Result<String, PaymentError> {
        self.checkouts.lock().unwrap().push((
            price_id.into(),
            mode.into(),
            idempotency_key.into(),
            return_base_url.into(),
        ));
        match self.checkout_error {
            Some(error) => Err(error()),
            None => Ok("https://stripe.test/cs".into()),
        }
    }
}

#[async_trait]
impl WebhookEventHandler for Stub {
    async fn handle_webhook_event(&self, event: WebhookEvent) -> Result<(), PaymentError> {
        self.events.lock().unwrap().push(event);
        if self.webhook_fails {
            return Err(anyhow::anyhow!("secret detail").into());
        }
        Ok(())
    }
}

#[async_trait]
impl MembershipPricingService for Stub {
    async fn membership_prices(&self) -> Result<MembershipPrices, PaymentError> {
        Ok(MembershipPrices {
            monthly: Some(price("price_m")),
            yearly: None,
        })
    }
}

fn price(id: &str) -> Price {
    Price {
        id: id.into(),
        unit_amount: 1200,
        currency: "usd".into(),
        interval: "month".into(),
    }
}

#[derive(Default)]
struct BillingStub {
    subscription: Option<Subscription>,
    portals: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl SubscriptionReader for BillingStub {
    async fn current_subscription(&self, _: Uuid) -> Result<Option<Subscription>, PaymentError> {
        Ok(self.subscription.clone())
    }
}

#[async_trait]
impl PortalSessionCreator for BillingStub {
    async fn create_portal_session(
        &self,
        customer_id: &str,
        return_url: &str,
    ) -> anyhow::Result<String> {
        self.portals
            .lock()
            .unwrap()
            .push((customer_id.into(), return_url.into()));
        Ok("https://billing.stripe.test/session".into())
    }
}

#[async_trait]
impl PriceFetcher for BillingStub {
    async fn fetch_price(&self, price_id: &str) -> anyhow::Result<Price> {
        Ok(price(price_id))
    }
}

fn handler(stub: Arc<Stub>, billing: Option<Arc<BillingStub>>) -> Arc<HttpHandler> {
    let handler = HttpHandler {
        checkout: stub.clone(),
        webhooks: stub.clone(),
        membership: stub,
        webhook_secret: "whsec_test".into(),
        origins: ReturnOrigins::new(&["https://realtalk.test".into()]),
        billing: None,
    };
    Arc::new(match billing {
        Some(billing) => handler.with_billing(billing.clone(), billing.clone(), Some(billing)),
        None => handler,
    })
}

struct Call<'a> {
    method: &'a str,
    uri: &'a str,
    body: Vec<u8>,
    signed_in: bool,
    headers: Vec<(&'a str, String)>,
}

impl<'a> Call<'a> {
    fn new(method: &'a str, uri: &'a str) -> Self {
        Self {
            method,
            uri,
            body: Vec::new(),
            signed_in: true,
            headers: Vec::new(),
        }
    }

    async fn send(self, handler: Arc<HttpHandler>) -> (StatusCode, HeaderMap, String) {
        let mut builder = Request::builder().method(self.method).uri(self.uri);
        for (name, value) in self.headers {
            builder = builder.header(name, value);
        }
        let mut request = builder.body(Body::from(self.body)).unwrap();
        if self.signed_in {
            request.extensions_mut().insert(Identity {
                user_id: Uuid::new_v4(),
                clerk_user_id: "user_1".into(),
            });
        }
        let response = public_routes(handler.clone())
            .merge(routes(handler))
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), 1 << 16).await.unwrap();
        (status, headers, String::from_utf8(body.to_vec()).unwrap())
    }
}

fn checkout_call(body: &str) -> Call<'static> {
    let mut call = Call::new("POST", "/api/v1/checkout-sessions");
    call.body = body.as_bytes().to_vec();
    call
}

const MONTHLY: &str = r#"{"price_id":"price_m","mode":"subscription"}"#;

#[tokio::test]
async fn checkout_passes_the_key_and_trusted_origin() {
    let stub = Arc::new(Stub::default());
    let mut call = checkout_call(MONTHLY);
    call.headers = vec![
        ("idempotency-key", "client-1".into()),
        ("origin", "https://evil.test".into()),
    ];
    let (status, headers, body) = call.send(handler(stub.clone(), None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(body, "{\"url\":\"https://stripe.test/cs\"}\n");
    assert_eq!(
        stub.checkouts.lock().unwrap()[0],
        (
            "price_m".into(),
            "subscription".into(),
            "client-1".into(),
            "https://realtalk.test".into()
        )
    );
}

#[tokio::test]
async fn checkout_conflicts_return_409_with_a_human_message() {
    let cases: [Conflict; 3] = [
        (
            || PaymentError::AlreadySubscribed,
            ALREADY_SUBSCRIBED_MESSAGE,
        ),
        (
            || PaymentError::SubscriptionNeedsAttention,
            NEEDS_ATTENTION_MESSAGE,
        ),
        (
            || PaymentError::CheckoutInProgress,
            CHECKOUT_IN_PROGRESS_MESSAGE,
        ),
    ];
    for (error, message) in cases {
        let stub = Arc::new(Stub {
            checkout_error: Some(error),
            ..Default::default()
        });
        let (status, _, body) = checkout_call(MONTHLY).send(handler(stub, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body, format!("{{\"error\":\"{message}\"}}\n"));
    }
    let stub = Arc::new(Stub {
        checkout_error: Some(|| anyhow::anyhow!("secret detail").into()),
        ..Default::default()
    });
    let (status, _, body) = checkout_call(MONTHLY).send(handler(stub, None)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!body.contains("secret detail"));
}

#[tokio::test]
async fn checkout_requests_are_decoded_strictly() {
    for (body, message) in [
        ("", INVALID_JSON),
        ("[]", INVALID_JSON),
        (r#"{"price_id":"p","extra":1}"#, INVALID_JSON),
        (r#"{"price_id":1}"#, INVALID_JSON),
        (r#"{"price_id":"p"} x"#, ONE_OBJECT),
    ] {
        let (status, _, answer) = checkout_call(body)
            .send(handler(Arc::default(), None))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(answer, format!("{{\"error\":\"{message}\"}}\n"), "{body}");
    }
}

fn event_body() -> Vec<u8> {
    format!(
        r#"{{"id":"evt_1","object":"event","api_version":"{STRIPE_API_VERSION}","created":1750000000,"type":"customer.subscription.updated","data":{{"object":{{"id":"sub_1"}}}}}}"#
    )
    .into_bytes()
}

fn webhook_call(body: Vec<u8>, secret: &str) -> Call<'static> {
    let mut call = Call::new("POST", "/api/v1/stripe/webhook");
    call.signed_in = false;
    call.headers = vec![(
        "stripe-signature",
        sign(Utc::now().timestamp(), &body, secret),
    )];
    call.body = body;
    call
}

#[tokio::test]
async fn webhooks_verify_then_pass_the_event_time() {
    let stub = Arc::new(Stub::default());
    let (status, _, body) = webhook_call(event_body(), "whsec_test")
        .send(handler(stub.clone(), None))
        .await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, ""));
    assert_eq!(
        stub.events.lock().unwrap()[0].created_at,
        Utc.timestamp_opt(1_750_000_000, 0).unwrap()
    );
}

#[tokio::test]
async fn webhooks_reject_bad_signatures_oversized_bodies_and_report_failures() {
    let stub = Arc::new(Stub {
        webhook_fails: true,
        ..Default::default()
    });
    let (status, _, body) = webhook_call(event_body(), "whsec_wrong")
        .send(handler(stub.clone(), None))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, "{\"error\":\"invalid webhook signature\"}\n");
    assert!(stub.events.lock().unwrap().is_empty());

    let (status, _, body) = webhook_call(vec![b'x'; MAX_BODY_BYTES + 1], "whsec_test")
        .send(handler(stub.clone(), None))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, "{\"error\":\"could not read request body\"}\n");

    let (status, _, body) = webhook_call(event_body(), "whsec_test")
        .send(handler(stub, None))
        .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body, "{\"error\":\"could not process webhook event\"}\n");
}

#[tokio::test]
async fn membership_prices_keep_null_intervals() {
    let mut call = Call::new("GET", "/api/v1/membership/prices");
    call.signed_in = false;
    let (_, _, body) = call.send(handler(Arc::default(), None)).await;
    assert_eq!(
        body,
        "{\"monthly\":{\"price_id\":\"price_m\",\"unit_amount\":1200,\"currency\":\"usd\",\"interval\":\"month\"},\"yearly\":null}\n"
    );
}

#[tokio::test]
async fn billing_requires_sign_in_and_may_be_disabled() {
    for (method, uri) in [
        ("GET", "/api/v1/me/billing"),
        ("POST", "/api/v1/billing-portal-sessions"),
        ("POST", "/api/v1/checkout-sessions"),
    ] {
        let mut call = Call::new(method, uri);
        call.signed_in = false;
        let (status, _, _) = call.send(handler(Arc::default(), None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        if uri != "/api/v1/checkout-sessions" {
            let (status, _, _) = Call::new(method, uri)
                .send(handler(Arc::default(), None))
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
    }
}

async fn billing_body(subscription: Option<Subscription>) -> String {
    let billing = Arc::new(BillingStub {
        subscription,
        ..Default::default()
    });
    let (status, headers, body) = Call::new("GET", "/api/v1/me/billing")
        .send(handler(Arc::default(), Some(billing)))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    body
}

#[tokio::test]
async fn billing_reports_the_plan_without_the_customer_id() {
    assert_eq!(billing_body(None).await, "{\"plan\":null}\n");
    let renewing = billing_body(Some(Subscription {
        stripe_customer_id: "cus_1".into(),
        price_id: "price_m".into(),
        status: "active".into(),
        ..Subscription::default()
    }))
    .await;
    assert_eq!(
        renewing,
        "{\"plan\":{\"status\":\"active\",\"price_id\":\"price_m\",\"unit_amount\":1200,\"currency\":\"usd\",\"interval\":\"month\",\"current_period_end\":null,\"cancel_at_period_end\":false,\"cancel_at\":null}}\n"
    );
    let cancelling = billing_body(Some(Subscription {
        status: "active".into(),
        cancel_at_period_end: true,
        cancel_at: Some(Utc.with_ymd_and_hms(2027, 1, 15, 8, 0, 0).unwrap()),
        ..Subscription::default()
    }))
    .await;
    assert_eq!(
        cancelling,
        "{\"plan\":{\"status\":\"active\",\"price_id\":\"\",\"unit_amount\":null,\"current_period_end\":null,\"cancel_at_period_end\":true,\"cancel_at\":\"2027-01-15T08:00:00Z\"}}\n"
    );
}

#[tokio::test]
async fn the_portal_opens_the_own_customer_and_returns_to_settings() {
    let billing = Arc::new(BillingStub::default());
    let (status, _, _) = Call::new("POST", "/api/v1/billing-portal-sessions")
        .send(handler(Arc::default(), Some(billing)))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let billing = Arc::new(BillingStub {
        subscription: Some(Subscription {
            stripe_customer_id: "cus_mine".into(),
            ..Subscription::default()
        }),
        ..Default::default()
    });
    let mut call = Call::new("POST", "/api/v1/billing-portal-sessions");
    call.headers = vec![("origin", "https://evil.test".into())];
    let (status, _, _) = call
        .send(handler(Arc::default(), Some(billing.clone())))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        billing.portals.lock().unwrap()[0],
        (
            "cus_mine".into(),
            "https://realtalk.test/me/settings/billing".into()
        )
    );
}
