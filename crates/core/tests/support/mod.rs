#![allow(dead_code)]

use std::sync::Arc;

use rt_core::accounts::{AccountService, PostgresAccountStore};
use rt_core::db;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::{Mutex, MutexGuard};
use uuid::Uuid;

static ONE_DATABASE_TEST_AT_A_TIME: Mutex<()> = Mutex::const_new(());

pub struct Database {
    pub pool: PgPool,
    _turn: MutexGuard<'static, ()>,
}

pub fn environment<const N: usize>(names: [&str; N]) -> Option<[String; N]> {
    let values = names.map(|name| std::env::var(name).unwrap_or_default());
    if values.iter().any(String::is_empty) {
        eprintln!(
            "skipping database test: set {} through cargo run -p rt-dev -- test",
            names.join(", ")
        );
        return None;
    }
    Some(values)
}

pub async fn database() -> Option<Database> {
    let [url] = environment(["TEST_DATABASE_URL"])?;
    let turn = ONE_DATABASE_TEST_AT_A_TIME.lock().await;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await
        .expect("connect to the test database");
    Some(Database { pool, _turn: turn })
}

pub fn unique(prefix: &str) -> String {
    format!("{prefix}_{}", &Uuid::new_v4().simple().to_string()[..12])
}

pub async fn account(pool: &PgPool) -> Uuid {
    AccountService::new(Arc::new(PostgresAccountStore::new(pool.clone())))
        .ensure_account(&format!("clerk-{}", Uuid::new_v4()))
        .await
        .expect("provision account")
}

pub async fn member(pool: &PgPool) -> Uuid {
    let id = account(pool).await;
    let mut tx = db::user_tx(pool, id).await.expect("begin user transaction");
    sqlx::query("INSERT INTO app.profiles (id, handle) VALUES ($1, $2)")
        .bind(id)
        .bind(unique("member"))
        .execute(&mut *tx)
        .await
        .expect("create profile");
    tx.commit().await.expect("commit profile");
    id
}
