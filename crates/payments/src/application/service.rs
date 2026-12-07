use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use uuid::Uuid;

use super::{
    AdTopUpCreditor, CheckoutService, CheckoutSessionCreator, EmailSender,
    MembershipPricingService, PriceFetcher, PurchaseStore, SubscriptionStore, WebhookEventHandler,
};
use crate::domain::stripe_objects::{
    CheckoutSessionObject, CustomerDetails, Metadata, SubscriptionObject, decode,
};
use crate::domain::subscription::{
    Subscription, checkout_subscription_status, grants_membership, is_terminal_status,
    optional_unix_time, subscription_period_end, subscription_price_id,
};
use crate::domain::{
    AD_TOP_UP_KIND, CheckoutMode, CheckoutRequest, CheckoutSessionStatus, METADATA_ACCOUNT_ID_KEY,
    METADATA_KIND_KEY, METADATA_PRICE_ID_KEY, MembershipPrices, MembershipPricing, PaymentError,
    PendingCheckout, Price, Purchase, WebhookEvent,
};

const CHECKOUT_LIFETIME: TimeDelta = TimeDelta::hours(1);
const MINIMUM_CHECKOUT_REMAINING: TimeDelta = TimeDelta::minutes(31);
const CHECKOUT_KEY_PREFIX: &str = "checkout-";

pub struct PaymentService {
    checkout: Arc<dyn CheckoutSessionCreator>,
    prices: Arc<dyn PriceFetcher>,
    subscriptions: Arc<dyn SubscriptionStore>,
    purchases: Arc<dyn PurchaseStore>,
    email: Option<Arc<dyn EmailSender>>,
    membership: MembershipPricing,
    ad_top_ups: Option<Arc<dyn AdTopUpCreditor>>,
    new_id: Box<dyn Fn() -> Uuid + Send + Sync>,
    pub(crate) now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl PaymentService {
    pub fn new(
        checkout: Arc<dyn CheckoutSessionCreator>,
        prices: Arc<dyn PriceFetcher>,
        subscriptions: Arc<dyn SubscriptionStore>,
        purchases: Arc<dyn PurchaseStore>,
        email: Option<Arc<dyn EmailSender>>,
        membership: MembershipPricing,
    ) -> Self {
        Self {
            checkout,
            prices,
            subscriptions,
            purchases,
            email,
            membership,
            ad_top_ups: None,
            new_id: Box::new(Uuid::new_v4),
            now: Box::new(Utc::now),
        }
    }

    pub fn with_ad_top_ups(mut self, creditor: Arc<dyn AdTopUpCreditor>) -> Self {
        self.ad_top_ups = Some(creditor);
        self
    }

    fn validate_checkout_input(
        &self,
        price_id: &str,
        mode: &str,
    ) -> Result<CheckoutMode, PaymentError> {
        let invalid = |message: &str| PaymentError::InvalidCheckout(message.to_string());
        if price_id.is_empty() {
            return Err(invalid("price_id is required"));
        }
        let mode = CheckoutMode::parse(mode)
            .ok_or_else(|| invalid(r#"mode must be "payment" or "subscription""#))?;
        let monthly = &self.membership.monthly_price_id;
        let yearly = &self.membership.yearly_price_id;
        let has_allowlist = !monthly.is_empty() || !yearly.is_empty();
        if mode == CheckoutMode::Subscription
            && has_allowlist
            && price_id != monthly
            && price_id != yearly
        {
            return Err(invalid("price_id is not an offered subscription price"));
        }
        Ok(mode)
    }

    async fn start_payment_checkout(
        &self,
        mut request: CheckoutRequest,
    ) -> Result<String, PaymentError> {
        if request.idempotency_key.is_empty() {
            request.idempotency_key = (self.new_id)().to_string();
        }
        Ok(self.checkout.create_checkout_session(request).await?.url)
    }

    async fn start_subscription_checkout(
        &self,
        request: CheckoutRequest,
    ) -> Result<String, PaymentError> {
        let expiry = (self.now)() + CHECKOUT_LIFETIME;
        let proposed = PendingCheckout {
            account_id: request.account_id,
            attempt_id: (self.new_id)(),
            price_id: request.price_id,
            customer_id: request.customer_id,
            return_base_url: request.return_base_url,
            session_id: String::new(),
            expires_at: DateTime::from_timestamp(expiry.timestamp(), 0).unwrap_or(expiry),
        };
        let pending = self
            .subscriptions
            .reserve_pending_checkout(&proposed)
            .await
            .map_err(|error| error.context("reserve checkout"))?;
        if pending.attempt_id == proposed.attempt_id {
            self.open_checkout(proposed).await
        } else if !pending.session_id.is_empty() {
            self.resume_checkout(pending, proposed).await
        } else if !self.can_still_create(&pending) {
            self.replace_checkout(pending, proposed).await
        } else if same_checkout(&pending, &proposed) {
            self.open_checkout(pending).await
        } else {
            Err(PaymentError::CheckoutInProgress)
        }
    }

    fn can_still_create(&self, pending: &PendingCheckout) -> bool {
        pending.expires_at - (self.now)() >= MINIMUM_CHECKOUT_REMAINING
    }

    async fn resume_checkout(
        &self,
        pending: PendingCheckout,
        proposed: PendingCheckout,
    ) -> Result<String, PaymentError> {
        let session = self
            .checkout
            .fetch_checkout_session(&pending.session_id)
            .await
            .map_err(|error| error.context("read earlier checkout session"))?;
        match session.status {
            CheckoutSessionStatus::Open => {
                if same_checkout(&pending, &proposed) {
                    return Ok(session.url);
                }
                self.expire_replaced_checkout(&session.id).await?;
            }
            CheckoutSessionStatus::Complete => {
                if !self
                    .subscription_ended(pending.account_id, &session.subscription_id)
                    .await?
                {
                    return Err(PaymentError::AlreadySubscribed);
                }
            }
            CheckoutSessionStatus::Expired => {}
            CheckoutSessionStatus::Unknown(status) => {
                return Err(PaymentError::Other(anyhow::anyhow!(
                    "earlier checkout session has unknown status {status:?}"
                )));
            }
        }
        self.replace_checkout(pending, proposed).await
    }

    async fn expire_replaced_checkout(&self, session_id: &str) -> Result<(), PaymentError> {
        let Err(expire_error) = self.checkout.expire_checkout_session(session_id).await else {
            return Ok(());
        };
        match self.checkout.fetch_checkout_session(session_id).await {
            Ok(latest) if latest.status != CheckoutSessionStatus::Open => {
                Err(PaymentError::CheckoutInProgress)
            }
            _ => Err(expire_error.context("expire replaced checkout session")),
        }
    }

    async fn subscription_ended(
        &self,
        account_id: Uuid,
        stripe_subscription_id: &str,
    ) -> Result<bool, PaymentError> {
        let subscription = self
            .subscriptions
            .find_subscription(account_id, stripe_subscription_id)
            .await
            .map_err(|error| error.context("read subscription of earlier checkout"))?;
        Ok(subscription.is_some_and(|subscription| is_terminal_status(&subscription.status)))
    }

    async fn replace_checkout(
        &self,
        stale: PendingCheckout,
        next: PendingCheckout,
    ) -> Result<String, PaymentError> {
        let replaced = self
            .subscriptions
            .replace_pending_checkout(stale.attempt_id, &next)
            .await
            .map_err(|error| error.context("replace checkout"))?;
        if !replaced {
            return Err(PaymentError::CheckoutInProgress);
        }
        self.open_checkout(next).await
    }

    async fn open_checkout(&self, pending: PendingCheckout) -> Result<String, PaymentError> {
        let created = self
            .checkout
            .create_checkout_session(CheckoutRequest {
                account_id: pending.account_id,
                price_id: pending.price_id.clone(),
                mode: CheckoutMode::Subscription,
                customer_id: pending.customer_id.clone(),
                idempotency_key: format!("{CHECKOUT_KEY_PREFIX}{}", pending.attempt_id),
                return_base_url: pending.return_base_url.clone(),
                expires_at: Some(pending.expires_at),
            })
            .await;
        let session = match created {
            Ok(session) => session,
            Err(PaymentError::CheckoutInProgress) => return Err(PaymentError::CheckoutInProgress),
            Err(error) => {
                self.release_checkout(&pending).await;
                return Err(error);
            }
        };
        let saved = self
            .subscriptions
            .save_checkout_session(pending.account_id, pending.attempt_id, &session.id)
            .await;
        match saved {
            Ok(true) => Ok(session.url),
            Ok(false) => {
                if let Err(error) = self.checkout.expire_checkout_session(&session.id).await {
                    tracing::error!(error = %error, "Expire superseded checkout session");
                }
                Err(PaymentError::CheckoutInProgress)
            }
            Err(error) => {
                self.release_checkout(&pending).await;
                Err(error.context("save checkout session"))
            }
        }
    }

    async fn release_checkout(&self, pending: &PendingCheckout) {
        if let Err(error) = self
            .subscriptions
            .release_pending_checkout(pending.account_id, pending.attempt_id)
            .await
        {
            tracing::error!(error = %error, "Release pending checkout");
        }
    }

    async fn fetch_configured_price(
        &self,
        price_id: &str,
        action: &str,
    ) -> Result<Option<Price>, PaymentError> {
        if price_id.is_empty() {
            return Ok(None);
        }
        let price = self
            .prices
            .fetch_price(price_id)
            .await
            .map_err(|error| anyhow::anyhow!("{action}: {error}"))?;
        Ok(Some(price))
    }

    async fn handle_checkout_completed(&self, raw: &[u8]) -> Result<(), PaymentError> {
        let session: CheckoutSessionObject =
            decode(raw).map_err(|error| anyhow::anyhow!("decode checkout session: {error}"))?;
        let account_id = account_id_from_metadata(&session.metadata)
            .map_err(|error| anyhow::anyhow!("checkout session completed: {error}"))?;

        if session.metadata.get(METADATA_KIND_KEY) == AD_TOP_UP_KIND {
            return self.credit_ad_top_up(account_id, &session).await;
        }

        let persisted = if session.mode == "subscription" {
            let (Some(subscription), Some(customer)) = (&session.subscription, &session.customer)
            else {
                return Err(PaymentError::Other(anyhow::anyhow!(
                    "subscription checkout session is missing subscription or customer"
                )));
            };
            self.subscriptions
                .upsert_subscription(&Subscription {
                    id: (self.new_id)(),
                    account_id,
                    stripe_customer_id: customer.id.clone(),
                    stripe_subscription_id: subscription.id.clone(),
                    price_id: subscription_price_id(subscription, &session.metadata),
                    status: checkout_subscription_status(&session.payment_status).to_string(),
                    ..Subscription::default()
                })
                .await
        } else {
            self.purchases
                .upsert_purchase(&Purchase {
                    id: (self.new_id)(),
                    account_id,
                    stripe_checkout_session_id: session.id.clone(),
                    price_id: session.metadata.get(METADATA_PRICE_ID_KEY).to_string(),
                    status: session.payment_status.clone(),
                })
                .await
        };
        persisted.map_err(|error| error.context("persist checkout completion"))?;

        self.send_confirmation_email(session.customer_details.as_ref())
            .await;
        Ok(())
    }

    async fn credit_ad_top_up(
        &self,
        account_id: Uuid,
        session: &CheckoutSessionObject,
    ) -> Result<(), PaymentError> {
        let Some(creditor) = &self.ad_top_ups else {
            return Err(PaymentError::Other(anyhow::anyhow!(
                "ad top-up completed but ad credits are not configured"
            )));
        };
        if session.payment_status != "paid" {
            return Ok(());
        }
        creditor
            .credit_top_up(account_id, &session.id, session.amount_total)
            .await
            .map_err(|error| anyhow::anyhow!("credit ad top-up: {error}"))?;
        Ok(())
    }

    async fn handle_subscription_changed(
        &self,
        raw: &[u8],
        event_at: DateTime<Utc>,
    ) -> Result<(), PaymentError> {
        let subscription: SubscriptionObject =
            decode(raw).map_err(|error| anyhow::anyhow!("decode subscription: {error}"))?;
        let account_id = account_id_from_metadata(&subscription.metadata)
            .map_err(|error| anyhow::anyhow!("subscription changed: {error}"))?;
        let Some(customer) = &subscription.customer else {
            return Err(PaymentError::Other(anyhow::anyhow!(
                "subscription is missing its customer"
            )));
        };
        self.subscriptions
            .upsert_subscription(&Subscription {
                id: (self.new_id)(),
                account_id,
                stripe_customer_id: customer.id.clone(),
                stripe_subscription_id: subscription.id.clone(),
                price_id: subscription_price_id(&subscription, &subscription.metadata),
                status: subscription.status.clone(),
                current_period_end: subscription_period_end(&subscription),
                cancel_at_period_end: subscription.cancel_at_period_end,
                cancel_at: optional_unix_time(subscription.cancel_at),
                event_at: Some(event_at),
            })
            .await
            .map_err(|error| error.context("persist subscription change"))
    }

    async fn send_confirmation_email(&self, customer: Option<&CustomerDetails>) {
        let (Some(email), Some(customer)) = (&self.email, customer) else {
            return;
        };
        if customer.email.is_empty() {
            return;
        }
        if let Err(error) = email
            .send_email(
                &customer.email,
                "Payment received",
                "<p>Thanks - your payment was received.</p>",
            )
            .await
        {
            tracing::error!(error = %error, "Send payment confirmation email");
        }
    }
}

fn same_checkout(a: &PendingCheckout, b: &PendingCheckout) -> bool {
    a.price_id == b.price_id
        && a.customer_id == b.customer_id
        && a.return_base_url == b.return_base_url
}

fn account_id_from_metadata(metadata: &Metadata) -> anyhow::Result<Uuid> {
    Uuid::parse_str(metadata.get(METADATA_ACCOUNT_ID_KEY)).map_err(|error| {
        anyhow::anyhow!("missing or invalid {METADATA_ACCOUNT_ID_KEY:?} metadata: {error}")
    })
}

#[async_trait]
impl CheckoutService for PaymentService {
    async fn start_checkout(
        &self,
        account_id: Uuid,
        price_id: &str,
        mode: &str,
        idempotency_key: &str,
        return_base_url: &str,
    ) -> Result<String, PaymentError> {
        let mode = self.validate_checkout_input(price_id, mode)?;
        let current = self
            .subscriptions
            .current_subscription(account_id)
            .await
            .map_err(|error| error.context("read subscription before checkout"))?;
        let request = CheckoutRequest {
            account_id,
            price_id: price_id.to_string(),
            mode,
            customer_id: current
                .as_ref()
                .map(|subscription| subscription.stripe_customer_id.clone())
                .unwrap_or_default(),
            idempotency_key: idempotency_key.to_string(),
            return_base_url: return_base_url.to_string(),
            expires_at: None,
        };
        if mode == CheckoutMode::Payment {
            return self.start_payment_checkout(request).await;
        }
        match current {
            Some(subscription) if !is_terminal_status(&subscription.status) => {
                Err(if grants_membership(&subscription.status) {
                    PaymentError::AlreadySubscribed
                } else {
                    PaymentError::SubscriptionNeedsAttention
                })
            }
            _ => self.start_subscription_checkout(request).await,
        }
    }
}

#[async_trait]
impl WebhookEventHandler for PaymentService {
    async fn handle_webhook_event(&self, event: WebhookEvent) -> Result<(), PaymentError> {
        match event.kind.as_str() {
            "checkout.session.completed" => self.handle_checkout_completed(&event.raw).await,
            "customer.subscription.created"
            | "customer.subscription.updated"
            | "customer.subscription.deleted" => {
                self.handle_subscription_changed(&event.raw, event.created_at)
                    .await
            }
            other => {
                tracing::debug!(r#type = %other, "Ignoring unhandled Stripe webhook event");
                Ok(())
            }
        }
    }
}

#[async_trait]
impl MembershipPricingService for PaymentService {
    async fn membership_prices(&self) -> Result<MembershipPrices, PaymentError> {
        Ok(MembershipPrices {
            monthly: self
                .fetch_configured_price(
                    &self.membership.monthly_price_id,
                    "fetch monthly membership price",
                )
                .await?,
            yearly: self
                .fetch_configured_price(
                    &self.membership.yearly_price_id,
                    "fetch yearly membership price",
                )
                .await?,
        })
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
