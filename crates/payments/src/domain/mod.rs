pub(crate) mod origins;
pub(crate) mod stripe_objects;
pub(crate) mod subscription;

use chrono::{DateTime, Utc};
use uuid::Uuid;

pub(crate) const METADATA_ACCOUNT_ID_KEY: &str = "account_id";
pub(crate) const METADATA_PRICE_ID_KEY: &str = "price_id";
pub(crate) const METADATA_KIND_KEY: &str = "kind";
pub(crate) const AD_TOP_UP_KIND: &str = "ad_topup";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckoutMode {
    Payment,
    Subscription,
}

impl CheckoutMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "payment" => Some(Self::Payment),
            "subscription" => Some(Self::Subscription),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Payment => "payment",
            Self::Subscription => "subscription",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutRequest {
    pub account_id: Uuid,
    pub price_id: String,
    pub mode: CheckoutMode,
    pub customer_id: String,
    pub idempotency_key: String,
    pub return_base_url: String,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckoutSessionStatus {
    Open,
    Complete,
    Expired,
    Unknown(String),
}

impl Default for CheckoutSessionStatus {
    fn default() -> Self {
        Self::Unknown(String::new())
    }
}

impl CheckoutSessionStatus {
    pub fn from_stripe(value: &str) -> Self {
        match value {
            "open" => Self::Open,
            "complete" => Self::Complete,
            "expired" => Self::Expired,
            other => Self::Unknown(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckoutSession {
    pub id: String,
    pub url: String,
    pub status: CheckoutSessionStatus,
    pub subscription_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCheckout {
    pub account_id: Uuid,
    pub attempt_id: Uuid,
    pub price_id: String,
    pub customer_id: String,
    pub return_base_url: String,
    pub session_id: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Purchase {
    pub id: Uuid,
    pub account_id: Uuid,
    pub stripe_checkout_session_id: String,
    pub price_id: String,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct WebhookEvent {
    pub kind: String,
    pub raw: Vec<u8>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct MembershipPricing {
    pub monthly_price_id: String,
    pub yearly_price_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Price {
    pub id: String,
    pub unit_amount: i64,
    pub currency: String,
    pub interval: String,
}

#[derive(Debug, Clone, Default)]
pub struct MembershipPrices {
    pub monthly: Option<Price>,
    pub yearly: Option<Price>,
}

#[derive(Debug, thiserror::Error)]
pub enum PaymentError {
    #[error("invalid checkout request: {0}")]
    InvalidCheckout(String),
    #[error("account already has a subscription")]
    AlreadySubscribed,
    #[error("account already has a subscription that needs attention")]
    SubscriptionNeedsAttention,
    #[error("a checkout is already in progress")]
    CheckoutInProgress,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl PaymentError {
    pub(crate) fn context(self, action: &str) -> Self {
        match self {
            Self::Other(error) => Self::Other(anyhow::anyhow!("{action}: {error}")),
            other => other,
        }
    }
}
