use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use rt_core::accounts::Viewer;
use rt_core::web;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::application::{
    CheckoutService, MembershipPricingService, PaymentService, PortalSessionCreator, PriceFetcher,
    SubscriptionReader, WebhookEventHandler,
};
use crate::domain::origins::ReturnOrigins;
use crate::domain::subscription::Subscription;
use crate::domain::{PaymentError, Price, WebhookEvent};
use crate::integration::webhook::construct_event;

const MAX_BODY_BYTES: usize = 1 << 20;
const ALREADY_SUBSCRIBED_MESSAGE: &str = "You already have Plus. Manage it in Settings.";
const CHECKOUT_IN_PROGRESS_MESSAGE: &str = "A checkout is already starting. Try again in a moment.";
const NEEDS_ATTENTION_MESSAGE: &str =
    "Your Plus subscription needs attention. Update billing in Settings.";
const INVALID_JSON: &str = "invalid JSON request";
const ONE_OBJECT: &str = "request body must contain one JSON object";
const CHECKOUT_FAILED: &str = "could not create checkout session";

struct Billing {
    reader: Arc<dyn SubscriptionReader>,
    portal: Arc<dyn PortalSessionCreator>,
    prices: Option<Arc<dyn PriceFetcher>>,
}

pub struct HttpHandler {
    checkout: Arc<dyn CheckoutService>,
    webhooks: Arc<dyn WebhookEventHandler>,
    membership: Arc<dyn MembershipPricingService>,
    webhook_secret: String,
    origins: ReturnOrigins,
    billing: Option<Billing>,
}

impl HttpHandler {
    pub fn new(
        service: Arc<PaymentService>,
        webhook_secret: String,
        allowed_origins: &[String],
    ) -> Self {
        Self {
            checkout: service.clone(),
            webhooks: service.clone(),
            membership: service,
            webhook_secret,
            origins: ReturnOrigins::new(allowed_origins),
            billing: None,
        }
    }

    pub fn with_billing(
        mut self,
        reader: Arc<dyn SubscriptionReader>,
        portal: Arc<dyn PortalSessionCreator>,
        prices: Option<Arc<dyn PriceFetcher>>,
    ) -> Self {
        self.billing = Some(Billing {
            reader,
            portal,
            prices,
        });
        self
    }

    pub fn return_origin(&self, headers: &HeaderMap) -> String {
        self.origins.resolve(
            &header_value(headers, "origin"),
            &header_value(headers, "referer"),
        )
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/stripe/webhook", post(receive_webhook))
        .route("/api/v1/membership/prices", get(membership_prices))
        .with_state(handler)
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/checkout-sessions", post(create_checkout_session))
        .route("/api/v1/me/billing", get(billing))
        .route(
            "/api/v1/billing-portal-sessions",
            post(create_portal_session),
        )
        .with_state(handler)
}

fn header_value(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
        .unwrap_or_default()
}

fn unauthenticated() -> Response {
    web::error(StatusCode::UNAUTHORIZED, "authentication required")
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CreateCheckoutSessionRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    price_id: String,
    #[serde(deserialize_with = "web::null_as_default")]
    mode: String,
}

#[derive(Serialize)]
struct UrlResponse {
    url: String,
}

fn decode_checkout_request(body: &[u8]) -> Result<CreateCheckoutSessionRequest, &'static str> {
    let mut decoder = serde_json::Deserializer::from_slice(body);
    let value = Value::deserialize(&mut decoder).map_err(|_| INVALID_JSON)?;
    let request = match value {
        Value::Null => CreateCheckoutSessionRequest::default(),
        Value::Object(_) => serde_json::from_value(value).map_err(|_| INVALID_JSON)?,
        _ => return Err(INVALID_JSON),
    };
    decoder.end().map_err(|_| ONE_OBJECT)?;
    Ok(request)
}

fn checkout_error(error: PaymentError) -> Response {
    match error {
        PaymentError::InvalidCheckout(_) => web::error(StatusCode::BAD_REQUEST, &error.to_string()),
        PaymentError::SubscriptionNeedsAttention => {
            web::error(StatusCode::CONFLICT, NEEDS_ATTENTION_MESSAGE)
        }
        PaymentError::AlreadySubscribed => {
            web::error(StatusCode::CONFLICT, ALREADY_SUBSCRIBED_MESSAGE)
        }
        PaymentError::CheckoutInProgress => {
            web::error(StatusCode::CONFLICT, CHECKOUT_IN_PROGRESS_MESSAGE)
        }
        PaymentError::Other(error) => {
            tracing::error!(error = %error, "Create checkout session");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, CHECKOUT_FAILED)
        }
    }
}

async fn create_checkout_session(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(account_id) = viewer.user_id() else {
        return unauthenticated();
    };
    let request = match web::read_body(body, MAX_BODY_BYTES).await {
        Ok(bytes) => decode_checkout_request(&bytes),
        Err(_) => Err(INVALID_JSON),
    };
    let request = match request {
        Ok(request) => request,
        Err(message) => return web::error(StatusCode::BAD_REQUEST, message),
    };
    let idempotency_key = header_value(&headers, "idempotency-key");
    let return_base_url = handler.return_origin(&headers);
    let checkout = handler.checkout.clone();
    let outcome = tokio::spawn(async move {
        checkout
            .start_checkout(
                account_id,
                &request.price_id,
                &request.mode,
                &idempotency_key,
                &return_base_url,
            )
            .await
    })
    .await;
    match outcome {
        Ok(Ok(url)) => web::json(StatusCode::OK, &UrlResponse { url }),
        Ok(Err(error)) => checkout_error(error),
        Err(error) => {
            tracing::error!(error = %error, "Create checkout session");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, CHECKOUT_FAILED)
        }
    }
}

#[derive(Serialize)]
struct PriceView {
    price_id: String,
    unit_amount: i64,
    currency: String,
    interval: String,
}

impl From<Price> for PriceView {
    fn from(price: Price) -> Self {
        Self {
            price_id: price.id,
            unit_amount: price.unit_amount,
            currency: price.currency,
            interval: price.interval,
        }
    }
}

#[derive(Serialize)]
struct MembershipPricesView {
    monthly: Option<PriceView>,
    yearly: Option<PriceView>,
}

async fn membership_prices(State(handler): State<Arc<HttpHandler>>) -> Response {
    match handler.membership.membership_prices().await {
        Ok(prices) => web::json(
            StatusCode::OK,
            &MembershipPricesView {
                monthly: prices.monthly.map(PriceView::from),
                yearly: prices.yearly.map(PriceView::from),
            },
        ),
        Err(error) => {
            tracing::error!(error = %error, "Fetch membership prices");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not load membership prices",
            )
        }
    }
}

async fn receive_webhook(
    State(handler): State<Arc<HttpHandler>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Ok(payload) = web::read_body(body, MAX_BODY_BYTES).await else {
        return web::error(StatusCode::BAD_REQUEST, "could not read request body");
    };
    let signature = header_value(&headers, "stripe-signature");
    let event = match construct_event(&payload, &signature, &handler.webhook_secret, Utc::now()) {
        Ok(event) => event,
        Err(error) => {
            tracing::debug!(error = %error, "Rejected Stripe webhook");
            return web::error(StatusCode::BAD_REQUEST, "invalid webhook signature");
        }
    };
    let failed = || {
        web::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not process webhook event",
        )
    };
    let kind = event.kind;
    let Some(raw) = event.object else {
        tracing::error!(r#type = %kind, error = "event has no data", "Handle Stripe webhook event");
        return failed();
    };
    let delivered = WebhookEvent {
        kind: kind.clone(),
        raw,
        created_at: DateTime::from_timestamp(event.created, 0).unwrap_or_default(),
    };
    match handler.webhooks.handle_webhook_event(delivered).await {
        Ok(()) => StatusCode::OK.into_response(),
        Err(error) => {
            tracing::error!(r#type = %kind, error = %error, "Handle Stripe webhook event");
            failed()
        }
    }
}

#[derive(Serialize)]
struct BillingView {
    plan: Option<PlanView>,
}

#[derive(Serialize)]
struct PlanView {
    status: String,
    price_id: String,
    unit_amount: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    currency: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    interval: String,
    #[serde(serialize_with = "web::serialize_optional_time")]
    current_period_end: Option<DateTime<Utc>>,
    cancel_at_period_end: bool,
    #[serde(serialize_with = "web::serialize_optional_time")]
    cancel_at: Option<DateTime<Utc>>,
}

async fn plan_view(billing: &Billing, subscription: Subscription) -> PlanView {
    let mut plan = PlanView {
        status: subscription.status,
        price_id: subscription.price_id,
        unit_amount: None,
        currency: String::new(),
        interval: String::new(),
        current_period_end: subscription.current_period_end,
        cancel_at_period_end: subscription.cancel_at_period_end,
        cancel_at: subscription.cancel_at,
    };
    if let Some(prices) = billing
        .prices
        .as_ref()
        .filter(|_| !plan.price_id.is_empty())
    {
        match prices.fetch_price(&plan.price_id).await {
            Ok(price) => {
                plan.unit_amount = Some(price.unit_amount);
                plan.currency = price.currency;
                plan.interval = price.interval;
            }
            Err(error) => tracing::warn!(error = %error, "Fetch plan price"),
        }
    }
    plan
}

fn billing_disabled() -> Response {
    web::error(StatusCode::NOT_FOUND, "billing is not enabled")
}

async fn billing(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let Some(account_id) = viewer.user_id() else {
        return unauthenticated();
    };
    let Some(billing) = &handler.billing else {
        return billing_disabled();
    };
    let subscription = match billing.reader.current_subscription(account_id).await {
        Ok(subscription) => subscription,
        Err(error) => {
            tracing::error!(error = %error, "Read subscription");
            return web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not load billing");
        }
    };
    let plan = match subscription {
        Some(subscription) => Some(plan_view(billing, subscription).await),
        None => None,
    };
    let mut response = web::json(StatusCode::OK, &BillingView { plan });
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn create_portal_session(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    headers: HeaderMap,
) -> Response {
    let Some(account_id) = viewer.user_id() else {
        return unauthenticated();
    };
    let Some(billing) = &handler.billing else {
        return billing_disabled();
    };
    let failed = || web::error(StatusCode::INTERNAL_SERVER_ERROR, "could not open billing");
    let subscription = match billing.reader.current_subscription(account_id).await {
        Ok(subscription) => subscription,
        Err(error) => {
            tracing::error!(error = %error, "Read subscription");
            return failed();
        }
    };
    let Some(customer_id) = subscription
        .map(|subscription| subscription.stripe_customer_id)
        .filter(|customer_id| !customer_id.is_empty())
    else {
        return web::error(StatusCode::CONFLICT, "no plan to manage yet");
    };
    let return_url = format!("{}/me/settings/billing", handler.return_origin(&headers));
    match billing
        .portal
        .create_portal_session(&customer_id, &return_url)
        .await
    {
        Ok(url) => web::json(StatusCode::OK, &UrlResponse { url }),
        Err(error) => {
            tracing::error!(error = %error, "Create billing portal session");
            failed()
        }
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
