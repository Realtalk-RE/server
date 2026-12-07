mod application;
mod domain;
mod storage;

use anyhow::Context;
use domain::{Roles, parse_command};
use sqlx::{Connection, PgConnection};
use storage::{MIGRATIONS, PostgresMigrationStore};

#[tokio::main]
async fn main() {
    rt_core::logging::configure();
    if let Err(error) = run().await {
        tracing::error!(error = format!("{error:#}"), "Migration command failed");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = parse_command(&args)?;
    let url = required("MIGRATION_DATABASE_URL")?;
    let roles = Roles {
        app: required("DB_EXPECTED_ROLE")?,
        migrator: required("DB_EXPECTED_MIGRATOR_ROLE")?,
    };
    let connection = PgConnection::connect(&url)
        .await
        .context("connect to migration database")?;
    let mut store = PostgresMigrationStore(connection);
    application::execute(&mut store, MIGRATIONS, &roles, command).await
}

fn required(name: &str) -> anyhow::Result<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .with_context(|| format!("{name} is required"))
}
