use std::collections::HashSet;

use anyhow::{Context, bail};

const USAGE: &str = "usage: migrate <up|up-to VERSION|status|version>";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Up { target: Option<i64> },
    Status,
    Version,
}

pub struct Roles {
    pub app: String,
    pub migrator: String,
}

pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub source: &'static str,
}

impl Migration {
    pub fn up_sql(&self, app_role: &str, migrator_role: &str) -> anyhow::Result<String> {
        let (_, after_up) = self
            .source
            .split_once("-- +goose Up")
            .with_context(|| format!("{} has no Up section", self.name))?;
        let up = after_up
            .split_once("-- +goose Down")
            .map_or(after_up, |(up, _)| up);
        anyhow::ensure!(
            !self.source.contains("-- +goose NO TRANSACTION"),
            "{} asks to run outside a transaction, which this runner does not support",
            self.name
        );
        Ok(up
            .replace("__APP_ROLE__", app_role)
            .replace("__MIGRATOR_ROLE__", migrator_role))
    }
}

pub fn parse_command(args: &[String]) -> anyhow::Result<Command> {
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["up"] => Ok(Command::Up { target: None }),
        ["up-to", version] => {
            let target = version
                .parse::<i64>()
                .ok()
                .filter(|parsed| *parsed >= 1)
                .with_context(|| format!("invalid migration version {version:?}"))?;
            Ok(Command::Up {
                target: Some(target),
            })
        }
        ["status"] => Ok(Command::Status),
        ["version"] => Ok(Command::Version),
        _ => bail!(USAGE),
    }
}

pub fn pending<'a>(
    all: &'a [Migration],
    applied: &HashSet<i64>,
    target: Option<i64>,
) -> Vec<&'a Migration> {
    all.iter()
        .filter(|migration| !applied.contains(&migration.version))
        .filter(|migration| target.is_none_or(|target| migration.version <= target))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::MIGRATIONS;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn parses_only_known_commands() {
        assert_eq!(
            parse_command(&args(&["up-to", "7"])).unwrap(),
            Command::Up { target: Some(7) }
        );
        for bad in [
            &[][..],
            &["down"],
            &["up", "1"],
            &["up-to"],
            &["up-to", "0"],
            &["up-to", "x"],
        ] {
            assert!(parse_command(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn pending_includes_missing_versions_up_to_the_target() {
        let applied: HashSet<i64> = [1, 3].into();
        let versions = |target| {
            pending(MIGRATIONS, &applied, target)
                .iter()
                .map(|migration| migration.version)
                .collect::<Vec<_>>()
        };
        assert_eq!(versions(Some(4)), [2, 4]);
        assert_eq!(versions(None).len(), MIGRATIONS.len() - 2);
    }

    #[test]
    fn versions_are_unique_and_ascending() {
        assert!(MIGRATIONS.len() >= 33);
        assert!(
            MIGRATIONS
                .windows(2)
                .all(|pair| pair[0].version < pair[1].version)
        );
    }

    #[test]
    fn every_migration_renders_both_roles_and_drops_the_down_section() {
        for migration in MIGRATIONS {
            let sql = migration.up_sql("app_role_x", "migrator_role_x").unwrap();
            assert!(!sql.contains("__APP_ROLE__"), "{}", migration.name);
            assert!(!sql.contains("__MIGRATOR_ROLE__"), "{}", migration.name);
            assert!(!sql.contains("+goose Down"), "{}", migration.name);
            assert!(!sql.trim().is_empty(), "{}", migration.name);
        }
    }
}
