#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::{NaiveDate, Utc};
use rt_portfolio::*;
use uuid::Uuid;

#[tokio::test]
async fn every_portfolio_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresStore::new(database.pool.clone());
    let owner = support::account(&database.pool).await;
    let stranger = support::account(&database.pool).await;
    let now = Utc::now();
    let property = Property {
        id: Uuid::new_v4(),
        input: Input {
            name: "Mesa duplex".into(),
            address: "1 Main St".into(),
            city: "Mesa".into(),
            market: "PHX".into(),
            property_type: "duplex".into(),
            units: 2,
            purchase_price: 400_000,
            current_value: 420_000,
            loan_balance: 300_000,
            monthly_rent: 3200,
            monthly_mortgage: 2000,
            monthly_expenses: 400,
            purchased_on: NaiveDate::from_ymd_opt(2025, 3, 1),
        },
        created_at: now,
        updated_at: now,
        value_as_of: NaiveDate::from_ymd_opt(2026, 1, 1),
        ..Property::default()
    };
    store.create(owner, &property).await.unwrap();

    let found = store.list(owner).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].input, property.input);
    assert_eq!(found[0].value_as_of, property.value_as_of);
    assert!(store.list(stranger).await.unwrap().is_empty());

    let mut changed = property.clone();
    changed.input.monthly_rent = 3300;
    changed.input.purchased_on = None;
    changed.value_as_of = None;
    assert!(!store.update(stranger, &changed).await.unwrap());
    assert!(store.update(owner, &changed).await.unwrap());
    let found = store.list(owner).await.unwrap();
    assert_eq!(found[0].input, changed.input);
    assert_eq!(found[0].value_as_of, None);

    assert!(!store.delete(stranger, property.id).await.unwrap());
    assert!(store.delete(owner, property.id).await.unwrap());
    assert!(store.list(owner).await.unwrap().is_empty());
}
