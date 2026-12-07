mod membership;
mod service;

use async_trait::async_trait;
use uuid::Uuid;

use crate::domain::subscription::Subscription;
use crate::domain::{
    CheckoutRequest, CheckoutSession, MembershipPrices, PaymentError, PendingCheckout, Price,
    Purchase, WebhookEvent,
};

pub use membership::SubscriptionMembership;
pub use service::PaymentService;

#[async_trait]
pub trait SubscriptionReader: Send + Sync {
    async fn current_subscription(
        &self,
        account_id: Uuid,
    ) -> Result<Option<Subscription>, PaymentError>;
}

#[async_trait]
pub trait PendingCheckoutStore: Send + Sync {
    async fn reserve_pending_checkout(
        &self,
        proposed: &PendingCheckout,
    ) -> Result<PendingCheckout, PaymentError>;
    async fn replace_pending_checkout(
        &self,
        stale_attempt_id: Uuid,
        next: &PendingCheckout,
    ) -> Result<bool, PaymentError>;
    async fn save_checkout_session(
        &self,
        account_id: Uuid,
        attempt_id: Uuid,
        session_id: &str,
    ) -> Result<bool, PaymentError>;
    async fn release_pending_checkout(
        &self,
        account_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<(), PaymentError>;
}

#[async_trait]
pub trait SubscriptionStore: SubscriptionReader + PendingCheckoutStore {
    async fn upsert_subscription(&self, subscription: &Subscription) -> Result<(), PaymentError>;
    async fn find_subscription(
        &self,
        acting_user_id: Uuid,
        stripe_subscription_id: &str,
    ) -> Result<Option<Subscription>, PaymentError>;
}

#[async_trait]
pub trait PurchaseStore: Send + Sync {
    async fn upsert_purchase(&self, purchase: &Purchase) -> Result<(), PaymentError>;
}

#[async_trait]
pub trait CheckoutSessionCreator: Send + Sync {
    async fn create_checkout_session(
        &self,
        request: CheckoutRequest,
    ) -> Result<CheckoutSession, PaymentError>;
    async fn fetch_checkout_session(
        &self,
        session_id: &str,
    ) -> Result<CheckoutSession, PaymentError>;
    async fn expire_checkout_session(&self, session_id: &str) -> Result<(), PaymentError>;
}

#[async_trait]
pub trait PortalSessionCreator: Send + Sync {
    async fn create_portal_session(
        &self,
        customer_id: &str,
        return_url: &str,
    ) -> anyhow::Result<String>;
}

#[async_trait]
pub trait PriceFetcher: Send + Sync {
    async fn fetch_price(&self, price_id: &str) -> anyhow::Result<Price>;
}

#[async_trait]
pub trait EmailSender: Send + Sync {
    async fn send_email(&self, to: &str, subject: &str, html_body: &str) -> anyhow::Result<()>;
}

#[async_trait]
pub trait AdTopUpCreditor: Send + Sync {
    async fn credit_top_up(
        &self,
        account_id: Uuid,
        stripe_session_id: &str,
        amount_cents: i64,
    ) -> anyhow::Result<()>;
}

#[async_trait]
pub trait CheckoutService: Send + Sync {
    async fn start_checkout(
        &self,
        account_id: Uuid,
        price_id: &str,
        mode: &str,
        idempotency_key: &str,
        return_base_url: &str,
    ) -> Result<String, PaymentError>;
}

#[async_trait]
pub trait WebhookEventHandler: Send + Sync {
    async fn handle_webhook_event(&self, event: WebhookEvent) -> Result<(), PaymentError>;
}

#[async_trait]
pub trait MembershipPricingService: Send + Sync {
    async fn membership_prices(&self) -> Result<MembershipPrices, PaymentError>;
}
