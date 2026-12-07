use async_trait::async_trait;
use rt_core::accounts::Viewer;
use uuid::Uuid;

use crate::application::{AdTopUpCreditor, EmailSender, SubscriptionMembership};
use crate::integration::stripe::StripeCheckoutSessionCreator;

#[async_trait]
impl EmailSender for rt_notifications::ResendEmailSender {
    async fn send_email(&self, to: &str, subject: &str, html_body: &str) -> anyhow::Result<()> {
        rt_notifications::EmailSender::send_email(self, to, subject, html_body).await
    }
}

#[async_trait]
impl AdTopUpCreditor for rt_ads::AdService {
    async fn credit_top_up(
        &self,
        account_id: Uuid,
        stripe_session_id: &str,
        amount_cents: i64,
    ) -> anyhow::Result<()> {
        Ok(
            rt_ads::AdService::credit_top_up(self, account_id, stripe_session_id, amount_cents)
                .await?,
        )
    }
}

#[async_trait]
impl rt_ads::TopUpCheckout for StripeCheckoutSessionCreator {
    async fn start_ad_top_up(
        &self,
        account_id: Uuid,
        amount_cents: i64,
        return_base_url: &str,
        idempotency_key: &str,
    ) -> anyhow::Result<String> {
        self.create_ad_top_up_session(account_id, amount_cents, return_base_url, idempotency_key)
            .await
    }
}

#[async_trait]
impl rt_metering::MembershipChecker for SubscriptionMembership {
    async fn is_member(&self, _: &Viewer, account_id: Uuid) -> anyhow::Result<bool> {
        Ok(self.has_membership(account_id).await?)
    }
}
