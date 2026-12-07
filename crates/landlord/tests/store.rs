#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::{DateTime, Days, NaiveDate, NaiveTime, TimeDelta, Utc};
use rt_landlord::*;
use sqlx::{PgPool, Row};
use uuid::Uuid;

struct Prices {
    pool: PgPool,
    store: PostgresStore,
    zip: String,
}

struct Reported {
    amount: i64,
    paid_days_ago: u64,
    sent_days_ago: u64,
    service: &'static str,
    zip: Option<String>,
    id: Option<Uuid>,
}

fn paid(amount: i64) -> Reported {
    Reported {
        amount,
        paid_days_ago: 0,
        sent_days_ago: 0,
        service: "rekey",
        zip: None,
        id: None,
    }
}

fn random_zip() -> String {
    format!("{:05}", Uuid::new_v4().as_u128() % 100_000)
}

fn days_ago(days: u64) -> NaiveDate {
    Utc::now()
        .date_naive()
        .checked_sub_days(Days::new(days))
        .unwrap()
}

fn midnight(date: NaiveDate) -> DateTime<Utc> {
    date.and_time(NaiveTime::MIN).and_utc()
}

fn amounts(line: &PriceLine) -> (i64, i64, i64, i64) {
    (line.low, line.median, line.high, line.reports)
}

impl Prices {
    fn new(pool: &PgPool) -> Self {
        Self {
            pool: pool.clone(),
            store: PostgresStore::new(pool.clone()),
            zip: random_zip(),
        }
    }

    async fn member(&self) -> Uuid {
        support::account(&self.pool).await
    }

    async fn report(&self, author: Uuid, reported: Reported) -> Uuid {
        let id = reported.id.unwrap_or_else(Uuid::new_v4);
        let report = PriceReport {
            id,
            author,
            zip: reported.zip.unwrap_or_else(|| self.zip.clone()),
            service: reported.service.to_string(),
            amount: reported.amount,
            paid_on: days_ago(reported.paid_days_ago),
            created: midnight(days_ago(reported.sent_days_ago)),
        };
        self.store.create_price_report(&report).await.unwrap();
        id
    }

    async fn new_member_reports(&self, reported: Reported) -> Uuid {
        let author = self.member().await;
        self.report(author, reported).await
    }

    async fn lines(&self) -> Vec<PriceLine> {
        self.store.price_summary(&self.zip).await.unwrap()
    }

    async fn only_line(&self) -> PriceLine {
        let mut lines = self.lines().await;
        assert_eq!(lines.len(), 1, "{lines:?}");
        lines.remove(0)
    }

    async fn zip_listed(&self) -> bool {
        self.store
            .price_zips()
            .await
            .unwrap()
            .iter()
            .any(|summary| summary.zip == self.zip)
    }
}

#[tokio::test]
async fn one_member_with_many_reports_cannot_control_the_numbers() {
    let Some(database) = support::database().await else {
        return;
    };
    let prices = Prices::new(&database.pool);
    prices.new_member_reports(paid(100)).await;
    prices.new_member_reports(paid(120)).await;
    let flooder = prices.member().await;
    for index in 0..20 {
        let flood = Reported {
            sent_days_ago: 20 - index,
            ..paid(900_000)
        };
        prices.report(flooder, flood).await;
    }

    assert_eq!(amounts(&prices.only_line().await), (100, 120, 900_000, 3));
}

#[tokio::test]
async fn only_each_members_latest_submitted_report_counts() {
    let Some(database) = support::database().await else {
        return;
    };
    let prices = Prices::new(&database.pool);
    let corrected = prices.member().await;
    let first = Reported {
        paid_days_ago: 1,
        sent_days_ago: 3,
        ..paid(9000)
    };
    prices.report(corrected, first).await;
    let correction = Reported {
        paid_days_ago: 40,
        sent_days_ago: 2,
        ..paid(110)
    };
    prices.report(corrected, correction).await;
    for (amount, paid_days_ago) in [(100, 50), (130, 60)] {
        let reported = Reported {
            paid_days_ago,
            ..paid(amount)
        };
        prices.new_member_reports(reported).await;
    }

    let line = prices.only_line().await;
    assert_eq!(amounts(&line), (100, 110, 130, 3));
    assert_eq!(line.latest, Some(days_ago(40)));
}

#[tokio::test]
async fn reports_submitted_at_the_same_instant_count_once() {
    let Some(database) = support::database().await else {
        return;
    };
    let prices = Prices::new(&database.pool);
    let twice = prices.member().await;
    let tail = Uuid::new_v4().as_u128() & (u128::MAX >> 32);
    let low = Uuid::from_u128(tail);
    let high = Uuid::from_u128((u128::from(u32::MAX) << 96) | tail);
    for (amount, id) in [(500, high), (5, low)] {
        let reported = Reported {
            id: Some(id),
            ..paid(amount)
        };
        prices.report(twice, reported).await;
    }
    prices.new_member_reports(paid(100)).await;
    prices.new_member_reports(paid(130)).await;

    assert_eq!(amounts(&prices.only_line().await), (100, 130, 500, 3));
}

#[tokio::test]
async fn repeat_reports_do_not_reach_the_member_minimum() {
    let Some(database) = support::database().await else {
        return;
    };
    let prices = Prices::new(&database.pool);
    let first = prices.member().await;
    let second = prices.member().await;
    for _ in 0..3 {
        prices.report(first, paid(100)).await;
        prices.report(second, paid(200)).await;
    }

    assert!(prices.lines().await.is_empty());
    assert!(!prices.zip_listed().await);
}

#[tokio::test]
async fn latest_report_is_per_service_and_zip() {
    let Some(database) = support::database().await else {
        return;
    };
    let prices = Prices::new(&database.pool);
    let busy = prices.member().await;
    let rekey = Reported {
        sent_days_ago: 3,
        ..paid(100)
    };
    prices.report(busy, rekey).await;
    let plumber = Reported {
        service: "plumber-visit",
        sent_days_ago: 2,
        ..paid(700)
    };
    prices.report(busy, plumber).await;
    let elsewhere = Reported {
        zip: Some(random_zip()),
        sent_days_ago: 1,
        ..paid(800)
    };
    prices.report(busy, elsewhere).await;
    for amount in [90, 110] {
        let author = prices.member().await;
        prices.report(author, paid(amount)).await;
        let plumber = Reported {
            service: "plumber-visit",
            ..paid(amount * 10)
        };
        prices.report(author, plumber).await;
    }

    let lines = prices.lines().await;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(amounts(&lines[0]), (700, 900, 1100, 3));
    assert_eq!(amounts(&lines[1]), (90, 100, 110, 3));
}

#[tokio::test]
async fn newer_submission_of_an_expired_price_does_not_hide_a_current_one() {
    let Some(database) = support::database().await else {
        return;
    };
    let prices = Prices::new(&database.pool);
    let returning = prices.member().await;
    let current = Reported {
        paid_days_ago: 10,
        sent_days_ago: 5,
        ..paid(110)
    };
    prices.report(returning, current).await;
    let expired = Reported {
        paid_days_ago: 3 * 366,
        sent_days_ago: 1,
        ..paid(9000)
    };
    prices.report(returning, expired).await;
    prices.new_member_reports(paid(100)).await;
    prices.new_member_reports(paid(130)).await;

    assert_eq!(amounts(&prices.only_line().await), (100, 110, 130, 3));
}

#[tokio::test]
async fn deleting_a_price_report_requires_the_owner() {
    let Some(database) = support::database().await else {
        return;
    };
    let prices = Prices::new(&database.pool);
    let owner = prices.member().await;
    let owned = prices.report(owner, paid(100)).await;
    let other = prices.member().await;
    prices.report(other, paid(120)).await;
    prices.new_member_reports(paid(130)).await;

    assert!(matches!(
        prices.store.delete_price_report(other, owned).await,
        Err(Error::NotFound)
    ));
    assert_eq!(amounts(&prices.only_line().await), (100, 120, 130, 3));
    assert!(prices.zip_listed().await);

    prices
        .store
        .delete_price_report(owner, owned)
        .await
        .unwrap();
    assert!(prices.lines().await.is_empty());
    assert!(!prices.zip_listed().await);
    assert!(matches!(
        prices.store.delete_price_report(owner, owned).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn deleting_the_latest_price_report_restores_the_earlier_one() {
    let Some(database) = support::database().await else {
        return;
    };
    let prices = Prices::new(&database.pool);
    let owner = prices.member().await;
    let earlier = Reported {
        sent_days_ago: 2,
        ..paid(110)
    };
    prices.report(owner, earlier).await;
    let latest = Reported {
        sent_days_ago: 1,
        ..paid(9000)
    };
    let mistake = prices.report(owner, latest).await;
    prices.new_member_reports(paid(100)).await;
    prices.new_member_reports(paid(130)).await;

    prices
        .store
        .delete_price_report(owner, mistake)
        .await
        .unwrap();
    assert_eq!(amounts(&prices.only_line().await), (100, 110, 130, 3));
}

#[tokio::test]
async fn price_functions_keep_their_security_settings() {
    let Some(database) = support::database().await else {
        return;
    };
    for signature in ["app.price_summary(text,integer)", "app.price_zips(integer)"] {
        let row = sqlx::query(
            "
            SELECT p.prosecdef, p.provolatile::text, pg_get_userbyid(p.proowner)::text, p.proconfig,
                   has_function_privilege(current_user, p.oid, 'EXECUTE'),
                   EXISTS (SELECT 1 FROM aclexplode(COALESCE(p.proacl, acldefault('f', p.proowner))) a
                           WHERE a.grantee = 0)
            FROM pg_proc p WHERE p.oid = to_regprocedure($1)",
        )
        .bind(signature)
        .fetch_one(&database.pool)
        .await
        .unwrap();
        let definer: bool = row.get(0);
        let volatility: String = row.get(1);
        let owner: String = row.get(2);
        let settings: Vec<String> = row.get(3);
        let app_can_execute: bool = row.get(4);
        let public_can_execute: bool = row.get(5);

        assert!(
            definer && app_can_execute && !public_can_execute,
            "{signature}"
        );
        assert_eq!(volatility, "s");
        if let Ok(migrator) = std::env::var("DB_EXPECTED_MIGRATOR_ROLE") {
            assert_eq!(owner, migrator);
        }
        assert_eq!(settings, ["search_path=pg_catalog, app"]);
    }
}

#[tokio::test]
async fn managers_and_reviews_run() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresStore::new(database.pool.clone());
    let actor = support::member(&database.pool).await;
    let id = Uuid::new_v4();
    let manager = NewManager {
        market: "PHX".into(),
        name: support::unique("Manager"),
        area: "Mesa".into(),
        fees: "8 percent".into(),
    };
    store
        .create_manager(actor, id, &manager, Utc::now())
        .await
        .unwrap();
    assert!(matches!(
        store
            .create_manager(actor, Uuid::new_v4(), &manager, Utc::now())
            .await,
        Err(Error::Duplicate)
    ));
    let review = NewReview {
        pays_on_time: 5,
        no_surprise_fees: 4,
        answers_fast: 3,
        good_tenants: 2,
        doors: 4,
        months: 12,
        late_months: 1,
        body: "Fine.".into(),
    };
    for _ in 0..2 {
        store
            .save_review(actor, id, &review, Utc::now())
            .await
            .unwrap();
    }
    assert!(matches!(
        store
            .save_review(actor, Uuid::new_v4(), &review, Utc::now())
            .await,
        Err(Error::NotFound)
    ));

    let found = store.get_manager(Some(actor), id).await.unwrap();
    assert_eq!((found.reviews, found.months, found.late_months), (1, 12, 1));
    assert_eq!(found.mine.map(|mine| mine.doors), Some(4));
    for viewer in [None, Some(actor)] {
        let listed = store.list_managers(viewer, "PHX").await.unwrap();
        assert!(listed.iter().any(|manager| manager.id == id));
    }

    store.delete_review(actor, id).await.unwrap();
    assert_eq!(store.get_manager(None, id).await.unwrap().reviews, 0);
}

#[tokio::test]
async fn shared_deals_run() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresStore::new(database.pool.clone());
    let author = support::account(&database.pool).await;
    let now = Utc::now();
    let token = Uuid::new_v4().simple().to_string();
    let deal = SharedDeal {
        id: Uuid::new_v4(),
        token: token.clone(),
        author_id: author,
        sender_name: "Sam".into(),
        phone: "+16025550100".into(),
        image: String::new(),
        image_alt: String::new(),
        statement: "Cash flows.".into(),
        breakdown: vec![Line {
            label: "Rent".into(),
            value: "$2,450".into(),
        }],
        caption: String::new(),
        created_at: now,
        expires_at: now + TimeDelta::days(30),
    };
    store.create_shared_deal(&deal).await.unwrap();

    let found = store.get_shared_deal(&token).await.unwrap();
    assert_eq!(found.breakdown, deal.breakdown);
    assert_eq!(found.author_id, author);
    let stranger = support::account(&database.pool).await;
    assert!(matches!(
        store.delete_shared_deal(stranger, &token).await,
        Err(Error::NotFound)
    ));
    store.delete_shared_deal(author, &token).await.unwrap();
    assert!(matches!(
        store.get_shared_deal(&token).await,
        Err(Error::NotFound)
    ));
}
