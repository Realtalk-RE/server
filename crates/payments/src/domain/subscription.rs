use std::cmp::Ordering;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::METADATA_PRICE_ID_KEY;
use super::stripe_objects::{Metadata, SubscriptionObject};

pub(crate) const TERMINAL_STATUSES: [&str; 2] = ["canceled", "incomplete_expired"];

pub(crate) const STATUS_PREFERENCE: [&str; 6] = [
    "active",
    "trialing",
    "past_due",
    "unpaid",
    "paused",
    "incomplete",
];

const STATUS_PROGRESS: [&str; 8] = [
    "incomplete",
    "trialing",
    "active",
    "past_due",
    "paused",
    "unpaid",
    "incomplete_expired",
    "canceled",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Subscription {
    pub id: Uuid,
    pub account_id: Uuid,
    pub stripe_customer_id: String,
    pub stripe_subscription_id: String,
    pub price_id: String,
    pub status: String,
    pub current_period_end: Option<DateTime<Utc>>,
    pub cancel_at_period_end: bool,
    pub cancel_at: Option<DateTime<Utc>>,
    pub event_at: Option<DateTime<Utc>>,
}

pub(crate) fn grants_membership(status: &str) -> bool {
    matches!(status, "active" | "trialing" | "past_due")
}

pub(crate) fn is_terminal_status(status: &str) -> bool {
    TERMINAL_STATUSES.contains(&status)
}

pub(crate) fn checkout_subscription_status(payment_status: &str) -> &'static str {
    if payment_status == "unpaid" {
        "incomplete"
    } else {
        "active"
    }
}

pub(crate) fn subscription_price_id(
    subscription: &SubscriptionObject,
    metadata: &Metadata,
) -> String {
    subscription
        .items
        .iter()
        .flat_map(|items| items.data.iter().flatten())
        .filter_map(|item| item.price.as_ref())
        .find(|price| !price.id.is_empty())
        .map_or_else(
            || metadata.get(METADATA_PRICE_ID_KEY).to_string(),
            |price| price.id.clone(),
        )
}

pub(crate) fn subscription_period_end(subscription: &SubscriptionObject) -> Option<DateTime<Utc>> {
    subscription
        .items
        .iter()
        .flat_map(|items| items.data.iter().flatten())
        .find(|item| item.current_period_end > 0)
        .and_then(|item| optional_unix_time(item.current_period_end))
}

pub(crate) fn optional_unix_time(seconds: i64) -> Option<DateTime<Utc>> {
    if seconds <= 0 {
        return None;
    }
    DateTime::from_timestamp(seconds, 0)
}

pub(crate) fn merge_subscription(
    stored: &Subscription,
    incoming: &Subscription,
) -> Option<Subscription> {
    if !supersedes(incoming, stored) {
        return None;
    }
    let price_id = if incoming.price_id.is_empty() {
        &stored.price_id
    } else {
        &incoming.price_id
    };
    Some(Subscription {
        status: incoming.status.clone(),
        price_id: price_id.clone(),
        current_period_end: incoming.current_period_end,
        cancel_at_period_end: incoming.cancel_at_period_end,
        cancel_at: incoming.cancel_at,
        event_at: incoming.event_at,
        ..stored.clone()
    })
}

fn supersedes(incoming: &Subscription, stored: &Subscription) -> bool {
    let Some(incoming_at) = incoming.event_at else {
        return false;
    };
    let incoming_terminal = is_terminal_status(&incoming.status);
    if incoming_terminal != is_terminal_status(&stored.status) {
        return incoming_terminal;
    }
    match stored.event_at {
        None => true,
        Some(stored_at) if stored_at != incoming_at => incoming_at > stored_at,
        Some(_) => compare_same_instant(incoming, stored) == Ordering::Greater,
    }
}

fn compare_same_instant(a: &Subscription, b: &Subscription) -> Ordering {
    status_progress(&a.status)
        .cmp(&status_progress(&b.status))
        .then_with(|| unix_or_zero(a.current_period_end).cmp(&unix_or_zero(b.current_period_end)))
        .then_with(|| renewal_preference(a).cmp(&renewal_preference(b)))
        .then_with(|| unix_or_zero(a.cancel_at).cmp(&unix_or_zero(b.cancel_at)))
        .then_with(|| a.price_id.cmp(&b.price_id))
}

fn status_progress(status: &str) -> Option<usize> {
    STATUS_PROGRESS.iter().position(|known| *known == status)
}

fn renewal_preference(subscription: &Subscription) -> u8 {
    u8::from(!(subscription.cancel_at_period_end || subscription.cancel_at.is_some()))
}

fn unix_or_zero(moment: Option<DateTime<Utc>>) -> i64 {
    moment.map_or(0, |moment| moment.timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: i64) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(seconds, 0)
    }

    fn state(status: &str, price: &str, event_at: Option<i64>) -> Subscription {
        Subscription {
            status: status.into(),
            price_id: price.into(),
            event_at: event_at.and_then(at),
            ..Subscription::default()
        }
    }

    fn permutations(events: &[Subscription]) -> Vec<Vec<Subscription>> {
        if events.len() <= 1 {
            return vec![events.to_vec()];
        }
        let mut all = Vec::new();
        for index in 0..events.len() {
            let mut rest = events.to_vec();
            let first = rest.remove(index);
            for mut tail in permutations(&rest) {
                tail.insert(0, first.clone());
                all.push(tail);
            }
        }
        all
    }

    fn replay(events: &[Subscription]) -> Subscription {
        events[1..]
            .iter()
            .fold(events[0].clone(), |current, event| {
                merge_subscription(&current, event).unwrap_or(current)
            })
    }

    #[test]
    fn delivery_order_never_changes_the_final_state() {
        let checkout = state("active", "price_checkout", None);
        let with_end = |mut subscription: Subscription| {
            subscription.current_period_end = at(500);
            subscription
        };
        let cancelling = |mut subscription: Subscription| {
            subscription.cancel_at_period_end = true;
            subscription.cancel_at = at(500);
            subscription
        };
        let cases = [
            (
                vec![
                    checkout.clone(),
                    with_end(state("active", "price_a", Some(10))),
                    with_end(state("canceled", "price_a", Some(20))),
                ],
                with_end(state("canceled", "price_a", Some(20))),
            ),
            (
                vec![
                    state("canceled", "price_a", Some(20)),
                    state("active", "price_a", Some(30)),
                ],
                state("canceled", "price_a", Some(20)),
            ),
            (
                vec![
                    checkout,
                    cancelling(state("active", "price_a", Some(10))),
                    state("active", "price_b", Some(20)),
                ],
                state("active", "price_b", Some(20)),
            ),
            (
                vec![
                    state("incomplete", "price_a", Some(10)),
                    state("active", "price_a", Some(10)),
                ],
                state("active", "price_a", Some(10)),
            ),
            (
                vec![
                    cancelling(state("active", "price_a", Some(10))),
                    state("active", "price_a", Some(10)),
                ],
                state("active", "price_a", Some(10)),
            ),
            (
                vec![
                    state("active", "price_a", Some(10)),
                    state("active", "price_b", Some(10)),
                ],
                state("active", "price_b", Some(10)),
            ),
        ];
        for (events, expected) in cases {
            for order in permutations(&events) {
                assert_eq!(replay(&order), expected, "order {order:?}");
            }
        }
    }

    #[test]
    fn legacy_rows_are_protected() {
        let cancelled = state("canceled", "price_a", None);
        let active = state("active", "price_a", Some(10));
        assert!(merge_subscription(&cancelled, &active).is_none());
        let live = state("past_due", "price_a", None);
        assert!(merge_subscription(&live, &state("active", "price_x", None)).is_none());
        assert!(merge_subscription(&live, &active).is_some());
    }
}
