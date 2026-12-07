use async_trait::async_trait;
use rt_core::db;
use sqlx::postgres::{PgArguments, PgRow};
use sqlx::query::Query;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::application::{
    PendingCheckoutStore, PurchaseStore, SubscriptionReader, SubscriptionStore,
};
use crate::domain::subscription::{
    STATUS_PREFERENCE, Subscription, TERMINAL_STATUSES, merge_subscription,
};
use crate::domain::{PaymentError, PendingCheckout, Purchase};

macro_rules! select_subscription_by_stripe_id {
    () => {
        "SELECT id, account_id, stripe_customer_id, stripe_subscription_id, price_id, status, current_period_end,
        cancel_at_period_end, cancel_at, state_event_at
     FROM app.subscriptions
     WHERE stripe_subscription_id = $1"
    };
}

const SELECT_SUBSCRIPTION_BY_STRIPE_ID: &str = select_subscription_by_stripe_id!();
const LOCK_SUBSCRIPTION_BY_STRIPE_ID: &str =
    concat!(select_subscription_by_stripe_id!(), " FOR UPDATE");

pub struct PostgresSubscriptionStore {
    pool: PgPool,
}

impl PostgresSubscriptionStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn change_one_pending_checkout(
        &self,
        acting_user_id: Uuid,
        action: &str,
        statement: Query<'static, Postgres, PgArguments>,
    ) -> Result<bool, PaymentError> {
        let mut tx = begin(&self.pool, acting_user_id).await?;
        let affected = statement
            .execute(&mut *tx)
            .await
            .map_err(failed(action))?
            .rows_affected();
        commit(tx).await?;
        Ok(affected == 1)
    }
}

fn failed(action: &str) -> impl Fn(sqlx::Error) -> PaymentError {
    move |error| PaymentError::Other(anyhow::anyhow!("{action}: {error}"))
}

async fn begin(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<Transaction<'static, Postgres>, PaymentError> {
    db::user_tx(pool, user_id)
        .await
        .map_err(failed("begin user transaction"))
}

async fn commit(tx: Transaction<'static, Postgres>) -> Result<(), PaymentError> {
    tx.commit().await.map_err(failed("commit user transaction"))
}

fn scan_subscription(row: Option<PgRow>) -> Result<Option<Subscription>, sqlx::Error> {
    row.map(|row| {
        Ok(Subscription {
            id: row.try_get(0)?,
            account_id: row.try_get(1)?,
            stripe_customer_id: row.try_get(2)?,
            stripe_subscription_id: row.try_get(3)?,
            price_id: row.try_get(4)?,
            status: row.try_get(5)?,
            current_period_end: row.try_get(6)?,
            cancel_at_period_end: row.try_get(7)?,
            cancel_at: row.try_get(8)?,
            event_at: row.try_get(9)?,
        })
    })
    .transpose()
}

async fn insert_subscription(
    tx: &mut Transaction<'static, Postgres>,
    subscription: &Subscription,
) -> Result<bool, PaymentError> {
    let affected = sqlx::query(
        "INSERT INTO app.subscriptions
            (id, account_id, stripe_customer_id, stripe_subscription_id, price_id, status, current_period_end,
             cancel_at_period_end, cancel_at, state_event_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         ON CONFLICT (stripe_subscription_id) DO NOTHING",
    )
    .bind(subscription.id)
    .bind(subscription.account_id)
    .bind(&subscription.stripe_customer_id)
    .bind(&subscription.stripe_subscription_id)
    .bind(&subscription.price_id)
    .bind(&subscription.status)
    .bind(subscription.current_period_end)
    .bind(subscription.cancel_at_period_end)
    .bind(subscription.cancel_at)
    .bind(subscription.event_at)
    .execute(&mut **tx)
    .await
    .map_err(failed("insert subscription"))?
    .rows_affected();
    Ok(affected == 1)
}

async fn update_subscription(
    tx: &mut Transaction<'static, Postgres>,
    subscription: &Subscription,
) -> Result<(), PaymentError> {
    sqlx::query(
        "UPDATE app.subscriptions SET
            price_id = $2,
            status = $3,
            current_period_end = $4,
            cancel_at_period_end = $5,
            cancel_at = $6,
            state_event_at = $7,
            updated_at = now()
         WHERE id = $1",
    )
    .bind(subscription.id)
    .bind(&subscription.price_id)
    .bind(&subscription.status)
    .bind(subscription.current_period_end)
    .bind(subscription.cancel_at_period_end)
    .bind(subscription.cancel_at)
    .bind(subscription.event_at)
    .execute(&mut **tx)
    .await
    .map_err(failed("update subscription"))?;
    Ok(())
}

#[async_trait]
impl SubscriptionReader for PostgresSubscriptionStore {
    async fn current_subscription(
        &self,
        account_id: Uuid,
    ) -> Result<Option<Subscription>, PaymentError> {
        let mut tx = begin(&self.pool, account_id).await?;
        let row = sqlx::query(
            "SELECT id, account_id, stripe_customer_id, stripe_subscription_id, price_id, status, current_period_end,
                cancel_at_period_end, cancel_at, state_event_at
             FROM app.subscriptions
             WHERE account_id = $1
             ORDER BY
                status = ANY($2::text[]),
                array_position($3::text[], status) NULLS LAST,
                (NOT status = ANY($2::text[])) AND (cancel_at_period_end OR cancel_at IS NOT NULL),
                current_period_end DESC NULLS LAST,
                state_event_at DESC NULLS LAST,
                stripe_subscription_id DESC
             LIMIT 1",
        )
        .bind(account_id)
        .bind(&TERMINAL_STATUSES[..])
        .bind(&STATUS_PREFERENCE[..])
        .fetch_optional(&mut *tx)
        .await
        .map_err(failed("read subscription"))?;
        let subscription = scan_subscription(row).map_err(failed("read subscription"))?;
        commit(tx).await?;
        Ok(subscription)
    }
}

#[async_trait]
impl SubscriptionStore for PostgresSubscriptionStore {
    async fn upsert_subscription(&self, subscription: &Subscription) -> Result<(), PaymentError> {
        let mut tx = begin(&self.pool, subscription.account_id).await?;
        if !insert_subscription(&mut tx, subscription).await? {
            let row = sqlx::query(LOCK_SUBSCRIPTION_BY_STRIPE_ID)
                .bind(&subscription.stripe_subscription_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(failed("read subscription"))?;
            let Some(stored) = scan_subscription(row).map_err(failed("read subscription"))? else {
                return Err(PaymentError::Other(anyhow::anyhow!(
                    "subscription belongs to another account"
                )));
            };
            if let Some(merged) = merge_subscription(&stored, subscription) {
                update_subscription(&mut tx, &merged).await?;
            }
        }
        commit(tx).await
    }

    async fn find_subscription(
        &self,
        acting_user_id: Uuid,
        stripe_subscription_id: &str,
    ) -> Result<Option<Subscription>, PaymentError> {
        let mut tx = begin(&self.pool, acting_user_id).await?;
        let row = sqlx::query(SELECT_SUBSCRIPTION_BY_STRIPE_ID)
            .bind(stripe_subscription_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failed("read subscription"))?;
        let subscription = scan_subscription(row).map_err(failed("read subscription"))?;
        commit(tx).await?;
        Ok(subscription)
    }
}

fn scan_pending_checkout(row: PgRow) -> Result<PendingCheckout, sqlx::Error> {
    Ok(PendingCheckout {
        account_id: row.try_get(0)?,
        attempt_id: row.try_get(1)?,
        price_id: row.try_get(2)?,
        customer_id: row.try_get(3)?,
        return_base_url: row.try_get(4)?,
        session_id: row.try_get(5)?,
        expires_at: row.try_get(6)?,
    })
}

#[async_trait]
impl PendingCheckoutStore for PostgresSubscriptionStore {
    async fn reserve_pending_checkout(
        &self,
        proposed: &PendingCheckout,
    ) -> Result<PendingCheckout, PaymentError> {
        let mut tx = begin(&self.pool, proposed.account_id).await?;
        sqlx::query(
            "INSERT INTO app.pending_checkouts (account_id, attempt_id, price_id, stripe_customer_id, return_base_url, expires_at)
             VALUES ($1, $2, $3, NULLIF($4, ''), NULLIF($5, ''), $6)
             ON CONFLICT (account_id) DO NOTHING",
        )
        .bind(proposed.account_id)
        .bind(proposed.attempt_id)
        .bind(&proposed.price_id)
        .bind(&proposed.customer_id)
        .bind(&proposed.return_base_url)
        .bind(proposed.expires_at)
        .execute(&mut *tx)
        .await
        .map_err(failed("insert pending checkout"))?;
        let row = sqlx::query(
            "SELECT account_id, attempt_id, price_id, COALESCE(stripe_customer_id, ''), COALESCE(return_base_url, ''),
                COALESCE(stripe_session_id, ''), expires_at
             FROM app.pending_checkouts
             WHERE account_id = $1",
        )
        .bind(proposed.account_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failed("read pending checkout"))?;
        let Some(row) = row else {
            return Err(PaymentError::CheckoutInProgress);
        };
        let pending = scan_pending_checkout(row).map_err(failed("read pending checkout"))?;
        commit(tx).await?;
        Ok(pending)
    }

    async fn replace_pending_checkout(
        &self,
        stale_attempt_id: Uuid,
        next: &PendingCheckout,
    ) -> Result<bool, PaymentError> {
        let statement = sqlx::query(
            "UPDATE app.pending_checkouts SET
                attempt_id = $3,
                price_id = $4,
                stripe_customer_id = NULLIF($5, ''),
                return_base_url = NULLIF($6, ''),
                stripe_session_id = NULL,
                expires_at = $7
             WHERE account_id = $1 AND attempt_id = $2",
        )
        .bind(next.account_id)
        .bind(stale_attempt_id)
        .bind(next.attempt_id)
        .bind(next.price_id.clone())
        .bind(next.customer_id.clone())
        .bind(next.return_base_url.clone())
        .bind(next.expires_at);
        self.change_one_pending_checkout(next.account_id, "replace pending checkout", statement)
            .await
    }

    async fn save_checkout_session(
        &self,
        account_id: Uuid,
        attempt_id: Uuid,
        session_id: &str,
    ) -> Result<bool, PaymentError> {
        let statement = sqlx::query(
            "UPDATE app.pending_checkouts SET stripe_session_id = $3
             WHERE account_id = $1 AND attempt_id = $2",
        )
        .bind(account_id)
        .bind(attempt_id)
        .bind(session_id.to_string());
        self.change_one_pending_checkout(account_id, "save checkout session", statement)
            .await
    }

    async fn release_pending_checkout(
        &self,
        account_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<(), PaymentError> {
        let statement = sqlx::query(
            "DELETE FROM app.pending_checkouts
             WHERE account_id = $1 AND attempt_id = $2 AND stripe_session_id IS NULL",
        )
        .bind(account_id)
        .bind(attempt_id);
        self.change_one_pending_checkout(account_id, "release pending checkout", statement)
            .await?;
        Ok(())
    }
}

pub struct PostgresPurchaseStore {
    pool: PgPool,
}

impl PostgresPurchaseStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl PurchaseStore for PostgresPurchaseStore {
    async fn upsert_purchase(&self, purchase: &Purchase) -> Result<(), PaymentError> {
        let mut tx = begin(&self.pool, purchase.account_id).await?;
        sqlx::query(
            "INSERT INTO app.purchases (id, account_id, stripe_checkout_session_id, price_id, status)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (stripe_checkout_session_id) DO UPDATE SET status = EXCLUDED.status",
        )
        .bind(purchase.id)
        .bind(purchase.account_id)
        .bind(&purchase.stripe_checkout_session_id)
        .bind(&purchase.price_id)
        .bind(&purchase.status)
        .execute(&mut *tx)
        .await
        .map_err(failed("upsert purchase"))?;
        commit(tx).await
    }
}
