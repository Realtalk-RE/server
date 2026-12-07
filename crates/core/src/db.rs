use std::str::FromStr;
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, Executor, PgPool, Postgres, Transaction};
use uuid::Uuid;

const DEFAULT_MAX_CONNS: u32 = 5;
const ROLE_CONN_LIMIT: u32 = 20;
const SLOW_QUERY_THRESHOLD: Duration = Duration::from_millis(200);
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONN_LIFETIME: Duration = Duration::from_secs(30 * 60);
const MAX_CONN_IDLE_TIME: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone)]
pub struct Config {
    pub url: String,
    pub expected_role: String,
    pub application_name: String,
    pub max_conns: u32,
    pub min_idle_conns: u32,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|name| std::env::var(name).unwrap_or_default())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> String) -> anyhow::Result<Self> {
        let url = lookup("DATABASE_URL");
        anyhow::ensure!(!url.is_empty(), "DATABASE_URL is required");
        let max_conns = max_connections(&lookup("DB_MAX_CONNS"))?;
        let expected_role = lookup("DB_EXPECTED_ROLE");
        anyhow::ensure!(!expected_role.is_empty(), "DB_EXPECTED_ROLE is required");
        let application_name = Some(lookup("DB_APPLICATION_NAME"))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "api".to_string());
        Ok(Self {
            url,
            expected_role,
            application_name,
            max_conns,
            min_idle_conns: 1,
        })
    }
}

fn max_connections(value: &str) -> anyhow::Result<u32> {
    if value.is_empty() {
        return Ok(DEFAULT_MAX_CONNS);
    }
    value
        .parse::<u32>()
        .ok()
        .filter(|parsed| (1..=ROLE_CONN_LIMIT).contains(parsed))
        .ok_or_else(|| anyhow::anyhow!("DB_MAX_CONNS must be between 1 and {ROLE_CONN_LIMIT}"))
}

pub async fn open(config: &Config) -> anyhow::Result<PgPool> {
    let options = PgConnectOptions::from_str(&config.url)
        .map_err(|_| anyhow::anyhow!("parse database URL"))?
        .application_name(&config.application_name)
        .log_slow_statements(tracing::log::LevelFilter::Warn, SLOW_QUERY_THRESHOLD);

    let pool = PgPoolOptions::new()
        .max_connections(config.max_conns)
        .min_connections(config.min_idle_conns)
        .acquire_timeout(ACQUIRE_TIMEOUT)
        .max_lifetime(MAX_CONN_LIFETIME)
        .idle_timeout(MAX_CONN_IDLE_TIME)
        .after_release(|connection, _| {
            Box::pin(async move { Ok(connection.execute("RESET ALL").await.is_ok()) })
        })
        .connect_with(options)
        .await
        .map_err(|error| anyhow::anyhow!("connect to database: {error}"))?;

    let role: String = sqlx::query_scalar("SELECT current_user::text")
        .fetch_one(&pool)
        .await?;
    anyhow::ensure!(
        role == config.expected_role,
        "connected as role {role:?}, expected {:?}",
        config.expected_role
    );
    Ok(pool)
}

pub async fn user_tx(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.user_id', $1, true)")
        .bind(user_id.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

pub fn error_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

pub fn constraint(error: &sqlx::Error) -> Option<&str> {
    error
        .as_database_error()
        .and_then(|database| database.constraint())
}

pub fn log_pool_stats(pool: &PgPool) {
    let idle = pool.num_idle();
    let total = pool.size() as usize;
    tracing::info!(
        acquired_conns = total.saturating_sub(idle),
        idle_conns = idle,
        total_conns = total,
        max_conns = pool.options().get_max_connections(),
        "Database pool stats"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_requires_url_and_role() {
        assert!(Config::from_lookup(|_| String::new()).is_err());
        let only_url = |name: &str| match name {
            "DATABASE_URL" => "postgres://x".to_string(),
            _ => String::new(),
        };
        assert!(Config::from_lookup(only_url).is_err());
    }

    #[test]
    fn max_connections_is_bounded() {
        assert_eq!(max_connections("").unwrap(), DEFAULT_MAX_CONNS);
        assert_eq!(max_connections("20").unwrap(), 20);
        assert!(max_connections("0").is_err());
        assert!(max_connections("21").is_err());
        assert!(max_connections("five").is_err());
    }
}
