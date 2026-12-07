#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::{Datelike, Months, NaiveDate, Utc};
use rt_metering::{Kind, PostgresStore, Store};
use sqlx::PgPool;
use uuid::Uuid;

fn this_month() -> NaiveDate {
    Utc::now().date_naive().with_day(1).unwrap()
}

async fn use_item(
    pool: &PgPool,
    account: Uuid,
    kind: Kind,
    item: &str,
    period: NaiveDate,
    limit: i64,
) -> (bool, i64) {
    PostgresStore::new(pool.clone())
        .record(account, kind, item, period, limit, Uuid::new_v4())
        .await
        .unwrap()
}

fn fresh_item() -> String {
    Uuid::new_v4().to_string()
}

#[tokio::test]
async fn meters_per_account_and_month() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let account = support::account(pool).await;
    let period = this_month();
    let first = fresh_item();

    for used in 1..=5 {
        let item = if used == 1 {
            first.clone()
        } else {
            fresh_item()
        };
        let got = use_item(pool, account, Kind::Article, &item, period, 5).await;
        assert_eq!(got, (true, used));
    }
    let sixth = use_item(pool, account, Kind::Article, &fresh_item(), period, 5).await;
    assert_eq!(sixth, (false, 5));
    let repeat = use_item(pool, account, Kind::Article, &first, period, 5).await;
    assert_eq!(repeat, (true, 5));

    let other = support::account(pool).await;
    let got = use_item(pool, other, Kind::Article, &fresh_item(), period, 5).await;
    assert_eq!(got, (true, 1));

    let next = period.checked_add_months(Months::new(1)).unwrap();
    let got = use_item(pool, account, Kind::Article, &fresh_item(), next, 5).await;
    assert_eq!(got, (true, 1));
}

#[tokio::test]
async fn concurrent_uses_never_pass_the_limit() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let account = support::account(pool).await;
    let period = this_month();

    let mut uses = tokio::task::JoinSet::new();
    for _ in 0..12 {
        let pool = pool.clone();
        uses.spawn(async move {
            use_item(&pool, account, Kind::Calculator, &fresh_item(), period, 4)
                .await
                .0
        });
    }
    let allowed = uses.join_all().await;

    assert_eq!(allowed.iter().filter(|allowed| **allowed).count(), 4);
}
