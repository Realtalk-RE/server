use std::collections::HashMap;

use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

pub(crate) trait Expandable: DeserializeOwned {
    fn from_id(id: String) -> Self;
}

fn expandable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Expandable,
{
    match Value::deserialize(deserializer)? {
        Value::Null => Ok(None),
        Value::String(id) => Ok(Some(T::from_id(id))),
        object @ Value::Object(_) => serde_json::from_value(object)
            .map(Some)
            .map_err(D::Error::custom),
        _ => Err(D::Error::custom("expected an id or an object")),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Metadata(Option<HashMap<String, Option<String>>>);

impl Metadata {
    pub(crate) fn get(&self, key: &str) -> &str {
        self.0
            .as_ref()
            .and_then(|map| map.get(key))
            .and_then(Option::as_deref)
            .unwrap_or_default()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Reference {
    #[serde(deserialize_with = "null_as_default")]
    pub id: String,
}

impl Expandable for Reference {
    fn from_id(id: String) -> Self {
        Self { id }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct CustomerDetails {
    #[serde(deserialize_with = "null_as_default")]
    pub email: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct CheckoutSessionObject {
    #[serde(deserialize_with = "null_as_default")]
    pub id: String,
    #[serde(deserialize_with = "null_as_default")]
    pub url: String,
    #[serde(deserialize_with = "null_as_default")]
    pub status: String,
    #[serde(deserialize_with = "null_as_default")]
    pub mode: String,
    #[serde(deserialize_with = "null_as_default")]
    pub payment_status: String,
    #[serde(deserialize_with = "null_as_default")]
    pub amount_total: i64,
    pub metadata: Metadata,
    #[serde(deserialize_with = "expandable")]
    pub customer: Option<Reference>,
    #[serde(deserialize_with = "expandable")]
    pub subscription: Option<SubscriptionObject>,
    pub customer_details: Option<CustomerDetails>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SubscriptionObject {
    #[serde(deserialize_with = "null_as_default")]
    pub id: String,
    #[serde(deserialize_with = "null_as_default")]
    pub status: String,
    pub metadata: Metadata,
    #[serde(deserialize_with = "expandable")]
    pub customer: Option<Reference>,
    pub items: Option<SubscriptionItems>,
    #[serde(deserialize_with = "null_as_default")]
    pub cancel_at_period_end: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub cancel_at: i64,
}

impl Expandable for SubscriptionObject {
    fn from_id(id: String) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SubscriptionItems {
    #[serde(deserialize_with = "null_as_default")]
    pub data: Vec<Option<SubscriptionItem>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SubscriptionItem {
    #[serde(deserialize_with = "expandable")]
    pub price: Option<Reference>,
    #[serde(deserialize_with = "null_as_default")]
    pub current_period_end: i64,
}

pub(crate) fn decode<T: DeserializeOwned + Default>(raw: &[u8]) -> Result<T, serde_json::Error> {
    Ok(serde_json::from_slice::<Option<T>>(raw)?.unwrap_or_default())
}
