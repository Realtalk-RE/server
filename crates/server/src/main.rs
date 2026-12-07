use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use rt_core::accounts::{AccountService, PostgresAccountStore};
use rt_core::db;
use rt_server::{compose, serve};

const POOL_STATS_INTERVAL: Duration = Duration::from_secs(5 * 60);
const DATABASE_OPEN_TIMEOUT: Duration = Duration::from_secs(10);

#[tokio::main]
async fn main() {
    rt_core::logging::configure();
    if let Err(error) = run().await {
        tracing::error!(error = format!("{error:#}"), "Server failed");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let database = db::Config::from_env().context("database config")?;
    let pool = tokio::time::timeout(DATABASE_OPEN_TIMEOUT, db::open(&database))
        .await
        .context("database connection timed out")?
        .context("database connection")?;

    let clerk = rt_auth::ClerkConfig::from_env().context("clerk configuration")?;
    let accounts = AccountService::new(Arc::new(PostgresAccountStore::new(pool.clone())));
    let auth = Arc::new(rt_auth::AuthService::new(
        Arc::new(rt_auth::ClerkTokenVerifier::new(&clerk).context("clerk configuration")?),
        Arc::new(accounts),
    ));
    let app = compose::build(pool.clone(), auth, &clerk)?;
    for task in app.background {
        tokio::spawn(task);
    }
    tokio::spawn(log_pool_stats(pool.clone()));

    serve::run(app.router, &serve::address_from_env()).await?;
    pool.close().await;
    Ok(())
}

async fn log_pool_stats(pool: sqlx::PgPool) {
    let mut ticker = tokio::time::interval(POOL_STATS_INTERVAL);
    ticker.tick().await;
    loop {
        ticker.tick().await;
        db::log_pool_stats(&pool);
    }
}
