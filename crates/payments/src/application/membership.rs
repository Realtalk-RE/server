use std::sync::Arc;

use uuid::Uuid;

use super::SubscriptionReader;
use crate::domain::PaymentError;
use crate::domain::subscription::grants_membership;

pub struct SubscriptionMembership {
    reader: Arc<dyn SubscriptionReader>,
}

impl SubscriptionMembership {
    pub fn new(reader: Arc<dyn SubscriptionReader>) -> Self {
        Self { reader }
    }

    pub async fn has_membership(&self, account_id: Uuid) -> Result<bool, PaymentError> {
        let subscription = self.reader.current_subscription(account_id).await?;
        Ok(subscription.is_some_and(|subscription| grants_membership(&subscription.status)))
    }
}
