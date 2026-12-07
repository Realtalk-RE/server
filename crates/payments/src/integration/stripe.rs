use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use reqwest::{Method, StatusCode, header};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::application::{CheckoutSessionCreator, PortalSessionCreator, PriceFetcher};
use crate::domain::stripe_objects::CheckoutSessionObject;
use crate::domain::{
    AD_TOP_UP_KIND, CheckoutMode, CheckoutRequest, CheckoutSession, CheckoutSessionStatus,
    METADATA_ACCOUNT_ID_KEY, METADATA_KIND_KEY, METADATA_PRICE_ID_KEY, PaymentError, Price,
};

pub const STRIPE_API_VERSION: &str = "2026-02-25.clover";

const API_BASE_URL: &str = "https://api.stripe.com";
const USER_AGENT: &str = "Stripe/v1 realtalk-server";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(80);
const MAX_NETWORK_RETRIES: u32 = 2;
const MIN_RETRY_DELAY_MILLIS: u64 = 500;
const MAX_RETRY_DELAY_MILLIS: u64 = 5000;
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 255;
const CUSTOMER_PARAM: &str = "customer";
const NEW_CUSTOMER_KEY_SUFFIX: &str = "-new-customer";
const RESOURCE_MISSING: &str = "resource_missing";
const IDEMPOTENCY_KEY_IN_USE: &str = "idempotency_key_in_use";
const LOCK_TIMEOUT: &str = "lock_timeout";

#[derive(Clone)]
pub struct Config {
    pub secret_key: String,
    pub webhook_secret: String,
    pub base_url: String,
    pub membership_monthly_price_id: String,
    pub membership_yearly_price_id: String,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> anyhow::Result<Self> {
        let trimmed = |name: &str| lookup(name).trim().to_string();
        let secret_key = trimmed("STRIPE_SECRET_KEY");
        anyhow::ensure!(!secret_key.is_empty(), "STRIPE_SECRET_KEY is required");
        let webhook_secret = trimmed("STRIPE_WEBHOOK_SECRET");
        anyhow::ensure!(
            !webhook_secret.is_empty(),
            "STRIPE_WEBHOOK_SECRET is required"
        );
        let base_url = trimmed("BASE_URL").trim_end_matches('/').to_string();
        anyhow::ensure!(!base_url.is_empty(), "BASE_URL is required");
        Ok(Self {
            secret_key,
            webhook_secret,
            base_url,
            membership_monthly_price_id: trimmed("STRIPE_PRICE_ID_MONTHLY"),
            membership_yearly_price_id: trimmed("STRIPE_PRICE_ID_YEARLY"),
        })
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct ApiError {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    code: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    message: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    param: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    r#type: String,
    #[serde(skip_deserializing)]
    status: u16,
    #[serde(skip_deserializing)]
    request_id: String,
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    error: Option<ApiError>,
}

#[derive(Debug, thiserror::Error)]
enum StripeError {
    #[error("{}", serde_json::to_string(.0).unwrap_or_default())]
    Api(Box<ApiError>),
    #[error("{0}")]
    Other(String),
}

impl StripeError {
    fn has_code(&self, code: &str) -> bool {
        matches!(self, Self::Api(error) if error.code == code)
    }

    fn is_missing_customer(&self) -> bool {
        matches!(self, Self::Api(error) if error.code == RESOURCE_MISSING && error.param == CUSTOMER_PARAM)
    }
}

struct Attempt {
    outcome: Result<Vec<u8>, StripeError>,
    retryable: bool,
}

pub struct StripeCheckoutSessionCreator {
    client: reqwest::Client,
    secret_key: String,
    base_url: String,
    api_base_url: String,
    max_retries: u32,
}

type Form = Vec<(String, String)>;

fn field(form: &mut Form, key: impl Into<String>, value: impl Into<String>) {
    form.push((key.into(), value.into()));
}

fn query_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                escaped.push(char::from(byte));
            }
            b' ' => escaped.push('+'),
            other => escaped.push_str(&format!("%{other:02X}")),
        }
    }
    escaped
}

fn encode(form: &Form) -> String {
    form.iter()
        .map(|(key, value)| {
            let key = query_escape(key).replace("%5B", "[").replace("%5D", "]");
            format!("{key}={}", query_escape(value))
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn new_idempotency_key() -> String {
    let nanos = Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let random = Uuid::new_v4().simple().to_string();
    format!("{nanos}_{}", &random[..6])
}

fn retry_delay(retry: u32) -> Duration {
    let base = MIN_RETRY_DELAY_MILLIS + MIN_RETRY_DELAY_MILLIS * u64::from(retry * retry);
    let delay = base.min(MAX_RETRY_DELAY_MILLIS);
    let jitter = (Uuid::new_v4().as_u128() % u128::from(delay / 4)) as u64;
    Duration::from_millis((delay - jitter).max(MIN_RETRY_DELAY_MILLIS))
}

fn read_failure(status: StatusCode, request_id: String, body: &[u8]) -> Attempt {
    match serde_json::from_slice::<ErrorEnvelope>(body) {
        Ok(ErrorEnvelope {
            error: Some(mut error),
        }) => {
            error.status = status.as_u16();
            error.request_id = request_id;
            let retryable = status == StatusCode::TOO_MANY_REQUESTS && error.code == LOCK_TIMEOUT;
            Attempt {
                outcome: Err(StripeError::Api(Box::new(error))),
                retryable,
            }
        }
        _ => Attempt {
            outcome: Err(StripeError::Other(
                String::from_utf8_lossy(body).into_owned(),
            )),
            retryable: true,
        },
    }
}

impl StripeCheckoutSessionCreator {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        Self::with_api_base_url(config, API_BASE_URL)
    }

    pub fn with_api_base_url(config: &Config, api_base_url: &str) -> anyhow::Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()?,
            secret_key: config.secret_key.clone(),
            base_url: config.base_url.clone(),
            api_base_url: api_base_url.trim_end_matches('/').to_string(),
            max_retries: MAX_NETWORK_RETRIES,
        })
    }

    async fn attempt(
        &self,
        method: &Method,
        url: &str,
        body: &str,
        idempotency_key: Option<&str>,
    ) -> Attempt {
        let mut request = self
            .client
            .request(method.clone(), url)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.secret_key))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header(header::USER_AGENT, USER_AGENT);
        if let Some(key) = idempotency_key {
            request = request.header("Idempotency-Key", key);
        }
        if method == Method::POST {
            request = request.body(body.to_string());
        }
        let transport = |error: reqwest::Error| Attempt {
            retryable: !(error.is_builder() || error.is_redirect()),
            outcome: Err(StripeError::Other(error.to_string())),
        };
        let response = match request.send().await {
            Ok(response) => response,
            Err(error) => return transport(error),
        };
        let status = response.status();
        let header_text = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        let request_id = header_text("Request-Id");
        let asked_to_retry = header_text("Stripe-Should-Retry") == "true";
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => return transport(error),
        };
        if status.as_u16() >= 400 {
            return read_failure(status, request_id, &bytes);
        }
        Attempt {
            outcome: Ok(bytes.to_vec()),
            retryable: asked_to_retry,
        }
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        form: &Form,
        idempotency_key: Option<&str>,
    ) -> Result<T, StripeError> {
        let idempotency_key = match idempotency_key {
            Some(key) => {
                let key = key.trim();
                if key.len() > MAX_IDEMPOTENCY_KEY_BYTES {
                    return Err(StripeError::Other(
                        "cannot use an idempotency key longer than 255 characters".into(),
                    ));
                }
                Some(key.to_string())
            }
            None => (method == Method::POST).then(new_idempotency_key),
        };
        let url = format!("{}{path}", self.api_base_url);
        let body = encode(form);
        let mut retry = 0;
        let bytes = loop {
            let attempt = self
                .attempt(&method, &url, &body, idempotency_key.as_deref())
                .await;
            if !attempt.retryable || retry >= self.max_retries {
                break attempt.outcome?;
            }
            tokio::time::sleep(retry_delay(retry)).await;
            retry += 1;
        };
        serde_json::from_slice(&bytes)
            .map_err(|error| StripeError::Other(format!("decode stripe response: {error}")))
    }

    fn return_base<'a>(&'a self, requested: &'a str) -> &'a str {
        let requested = requested.trim_end_matches('/');
        if requested.is_empty() {
            &self.base_url
        } else {
            requested
        }
    }

    fn checkout_form(&self, request: &CheckoutRequest) -> Form {
        let return_base = self.return_base(&request.return_base_url);
        let account_id = request.account_id.to_string();
        let mut form = Form::new();
        field(
            &mut form,
            "cancel_url",
            format!("{return_base}/billing/cancel"),
        );
        field(&mut form, "client_reference_id", account_id.as_str());
        if !request.customer_id.is_empty() {
            field(&mut form, "customer", request.customer_id.as_str());
        }
        if let Some(expires_at) = request.expires_at {
            field(&mut form, "expires_at", expires_at.timestamp().to_string());
        }
        field(&mut form, "line_items[0][price]", request.price_id.as_str());
        field(&mut form, "line_items[0][quantity]", "1");
        let metadata = [
            (METADATA_ACCOUNT_ID_KEY, account_id.as_str()),
            (METADATA_PRICE_ID_KEY, request.price_id.as_str()),
        ];
        for (key, value) in metadata {
            field(&mut form, format!("metadata[{key}]"), value);
        }
        field(&mut form, "mode", request.mode.as_str());
        if request.mode == CheckoutMode::Subscription {
            for (key, value) in metadata {
                field(
                    &mut form,
                    format!("subscription_data[metadata][{key}]"),
                    value,
                );
            }
        }
        field(
            &mut form,
            "success_url",
            format!("{return_base}/billing/success?session_id={{CHECKOUT_SESSION_ID}}"),
        );
        form
    }

    async fn post_checkout_session(
        &self,
        form: &Form,
        idempotency_key: &str,
    ) -> Result<CheckoutSessionObject, StripeError> {
        self.call(
            Method::POST,
            "/v1/checkout/sessions",
            form,
            Some(idempotency_key),
        )
        .await
    }

    pub(crate) async fn create_ad_top_up_session(
        &self,
        account_id: Uuid,
        amount_cents: i64,
        return_base_url: &str,
        idempotency_key: &str,
    ) -> anyhow::Result<String> {
        let return_base = self.return_base(return_base_url);
        let account_id = account_id.to_string();
        let mut form = Form::new();
        field(&mut form, "cancel_url", format!("{return_base}/ads"));
        field(&mut form, "client_reference_id", account_id.as_str());
        field(&mut form, "line_items[0][price_data][currency]", "usd");
        field(
            &mut form,
            "line_items[0][price_data][product_data][name]",
            "RealTalk ad credit",
        );
        field(
            &mut form,
            "line_items[0][price_data][unit_amount]",
            amount_cents.to_string(),
        );
        field(&mut form, "line_items[0][quantity]", "1");
        field(
            &mut form,
            format!("metadata[{METADATA_ACCOUNT_ID_KEY}]"),
            account_id.as_str(),
        );
        field(
            &mut form,
            format!("metadata[{METADATA_KIND_KEY}]"),
            AD_TOP_UP_KIND,
        );
        field(&mut form, "mode", CheckoutMode::Payment.as_str());
        field(
            &mut form,
            "success_url",
            format!("{return_base}/ads?topup=success"),
        );
        let session = self
            .post_checkout_session(&form, idempotency_key)
            .await
            .map_err(|error| anyhow::anyhow!("create stripe ad top-up session: {error}"))?;
        Ok(session.url)
    }
}

fn to_checkout_session(session: CheckoutSessionObject) -> CheckoutSession {
    CheckoutSession {
        status: CheckoutSessionStatus::from_stripe(&session.status),
        id: session.id,
        url: session.url,
        subscription_id: session
            .subscription
            .map(|subscription| subscription.id)
            .unwrap_or_default(),
    }
}

fn failed(action: &str, error: StripeError) -> PaymentError {
    PaymentError::Other(anyhow::anyhow!("{action}: {error}"))
}

fn session_path(session_id: &str) -> String {
    format!("/v1/checkout/sessions/{}", query_escape(session_id))
}

#[async_trait]
impl CheckoutSessionCreator for StripeCheckoutSessionCreator {
    async fn create_checkout_session(
        &self,
        mut request: CheckoutRequest,
    ) -> Result<CheckoutSession, PaymentError> {
        loop {
            let form = self.checkout_form(&request);
            match self
                .post_checkout_session(&form, &request.idempotency_key)
                .await
            {
                Ok(session) => return Ok(to_checkout_session(session)),
                Err(error) if !request.customer_id.is_empty() && error.is_missing_customer() => {
                    request.customer_id.clear();
                    request.idempotency_key.push_str(NEW_CUSTOMER_KEY_SUFFIX);
                }
                Err(error) if error.has_code(IDEMPOTENCY_KEY_IN_USE) => {
                    return Err(PaymentError::CheckoutInProgress);
                }
                Err(error) => return Err(failed("create stripe checkout session", error)),
            }
        }
    }

    async fn fetch_checkout_session(
        &self,
        session_id: &str,
    ) -> Result<CheckoutSession, PaymentError> {
        match self
            .call::<CheckoutSessionObject>(
                Method::GET,
                &session_path(session_id),
                &Form::new(),
                None,
            )
            .await
        {
            Ok(session) => Ok(to_checkout_session(session)),
            Err(error) if error.has_code(RESOURCE_MISSING) => Ok(CheckoutSession {
                id: session_id.to_string(),
                status: CheckoutSessionStatus::Expired,
                ..CheckoutSession::default()
            }),
            Err(error) => Err(failed("retrieve stripe checkout session", error)),
        }
    }

    async fn expire_checkout_session(&self, session_id: &str) -> Result<(), PaymentError> {
        let path = format!("{}/expire", session_path(session_id));
        self.call::<CheckoutSessionObject>(Method::POST, &path, &Form::new(), None)
            .await
            .map_err(|error| failed("expire stripe checkout session", error))?;
        Ok(())
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PortalSessionObject {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    url: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RecurringObject {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    interval: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PriceObject {
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    id: String,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    unit_amount: i64,
    #[serde(deserialize_with = "rt_core::web::null_as_default")]
    currency: String,
    recurring: Option<RecurringObject>,
}

#[async_trait]
impl PortalSessionCreator for StripeCheckoutSessionCreator {
    async fn create_portal_session(
        &self,
        customer_id: &str,
        return_url: &str,
    ) -> anyhow::Result<String> {
        let mut form = Form::new();
        field(&mut form, "customer", customer_id);
        field(&mut form, "return_url", return_url);
        let session: PortalSessionObject = self
            .call(Method::POST, "/v1/billing_portal/sessions", &form, None)
            .await
            .map_err(|error| anyhow::anyhow!("create stripe billing portal session: {error}"))?;
        Ok(session.url)
    }
}

#[async_trait]
impl PriceFetcher for StripeCheckoutSessionCreator {
    async fn fetch_price(&self, price_id: &str) -> anyhow::Result<Price> {
        let path = format!("/v1/prices/{}", query_escape(price_id));
        let price: PriceObject = self
            .call(Method::GET, &path, &Form::new(), None)
            .await
            .map_err(|error| anyhow::anyhow!("retrieve stripe price {price_id:?}: {error}"))?;
        Ok(Price {
            id: price.id,
            unit_amount: price.unit_amount,
            currency: price.currency,
            interval: price
                .recurring
                .map(|recurring| recurring.interval)
                .unwrap_or_default(),
        })
    }
}

#[cfg(test)]
#[path = "stripe_tests.rs"]
mod tests;
