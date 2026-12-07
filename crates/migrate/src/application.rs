use std::collections::HashSet;

use anyhow::bail;
use async_trait::async_trait;

use crate::domain::{Command, Migration, Roles, pending};

#[async_trait]
pub trait MigrationStore: Send {
    async fn current_user(&mut self) -> anyhow::Result<String>;
    async fn ensure_version_table(&mut self) -> anyhow::Result<()>;
    async fn applied_versions(&mut self) -> anyhow::Result<HashSet<i64>>;
    async fn latest_version(&mut self) -> anyhow::Result<i64>;
    async fn apply(&mut self, migration: &Migration, sql: String) -> anyhow::Result<()>;
}

pub async fn execute(
    store: &mut dyn MigrationStore,
    migrations: &[Migration],
    roles: &Roles,
    command: Command,
) -> anyhow::Result<()> {
    let current = store.current_user().await?;
    if current != roles.migrator {
        bail!(
            "refusing migrations: expected role {:?}, got {current:?}",
            roles.migrator
        );
    }
    store.ensure_version_table().await?;
    match command {
        Command::Up { target } => up(store, migrations, roles, target).await,
        Command::Status => status(store, migrations).await,
        Command::Version => {
            println!("{}", store.latest_version().await?);
            Ok(())
        }
    }
}

async fn up(
    store: &mut dyn MigrationStore,
    migrations: &[Migration],
    roles: &Roles,
    target: Option<i64>,
) -> anyhow::Result<()> {
    let applied = store.applied_versions().await?;
    let todo = pending(migrations, &applied, target);
    if todo.is_empty() {
        tracing::info!("no migrations to run");
        return Ok(());
    }
    for migration in todo {
        let sql = migration.up_sql(&roles.app, &roles.migrator)?;
        store.apply(migration, sql).await?;
        tracing::info!(migration = migration.name, "Applied migration");
    }
    Ok(())
}

async fn status(store: &mut dyn MigrationStore, migrations: &[Migration]) -> anyhow::Result<()> {
    let applied = store.applied_versions().await?;
    for migration in migrations {
        let state = if applied.contains(&migration.version) {
            "Applied"
        } else {
            "Pending"
        };
        println!("{state:<8} {}", migration.name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIGRATIONS: &[Migration] = &[Migration {
        version: 1,
        name: "00001_a.sql",
        source: "-- +goose Up\nSELECT __APP_ROLE__;\n-- +goose Down\n",
    }];

    struct Store {
        user: &'static str,
        applied: Vec<String>,
    }

    #[async_trait]
    impl MigrationStore for Store {
        async fn current_user(&mut self) -> anyhow::Result<String> {
            Ok(self.user.to_string())
        }
        async fn ensure_version_table(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
        async fn applied_versions(&mut self) -> anyhow::Result<HashSet<i64>> {
            Ok(HashSet::new())
        }
        async fn latest_version(&mut self) -> anyhow::Result<i64> {
            Ok(0)
        }
        async fn apply(&mut self, _: &Migration, sql: String) -> anyhow::Result<()> {
            self.applied.push(sql.trim().to_string());
            Ok(())
        }
    }

    fn roles() -> Roles {
        Roles {
            app: "app_x".to_string(),
            migrator: "migrator_x".to_string(),
        }
    }

    #[tokio::test]
    async fn refuses_any_role_but_the_migrator() {
        let mut store = Store {
            user: "app_x",
            applied: Vec::new(),
        };
        let command = Command::Up { target: None };
        assert!(
            execute(&mut store, MIGRATIONS, &roles(), command)
                .await
                .is_err()
        );
        assert!(store.applied.is_empty());
    }

    #[tokio::test]
    async fn applies_pending_migrations_with_the_role_names() {
        let mut store = Store {
            user: "migrator_x",
            applied: Vec::new(),
        };
        let command = Command::Up { target: None };
        execute(&mut store, MIGRATIONS, &roles(), command)
            .await
            .unwrap();
        assert_eq!(store.applied, ["SELECT app_x;"]);
    }
}
