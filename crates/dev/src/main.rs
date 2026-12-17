mod env_file;
mod mock;

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};

const USAGE: &str = "usage: cargo run -p rt-dev -- {setup|migrate|migration-status|test|run|mock}";
const TEST_DATABASE_URL: &str =
    "postgres://realtalk_app:realtalk_app_test@127.0.0.1:55432/realtalk_test?sslmode=disable";
const TEST_MIGRATION_DATABASE_URL: &str = "postgres://realtalk_migrator:realtalk_migrator_test@127.0.0.1:55432/realtalk_test?sslmode=disable";
const TEST_SUPERUSER_DATABASE_URL: &str =
    "postgres://postgres:local_test_admin@127.0.0.1:55432/realtalk_test?sslmode=disable";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = run(&args) {
        eprintln!("Developer command failed: {error:#}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> anyhow::Result<()> {
    let [command] = args else { bail!(USAGE) };
    match command.as_str() {
        "setup" => setup(),
        "migrate" => cargo_with_env_file(&["run", "-p", "rt-migrate", "--", "up"]),
        "migration-status" => cargo_with_env_file(&["run", "-p", "rt-migrate", "--", "status"]),
        "test" => test(),
        "run" => cargo_with_env_file(&["run", "-p", "rt-server"]),
        "mock" => mock::run(&workspace(), &load_env_file().unwrap_or_default()),
        _ => bail!(USAGE),
    }
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn setup() -> anyhow::Result<()> {
    let target = workspace().join(".env");
    if target.try_exists().context("check .env")? {
        println!("Kept existing .env");
    } else {
        create_private(&target, &std::fs::read(workspace().join(".env.example"))?)?;
        println!("Created .env; add the database URLs supplied by the project owner");
    }
    execute("cargo", &["fetch", "--locked"], &BTreeMap::new())
}

fn create_private(path: &Path, content: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .context("create .env")?
        .write_all(content)
        .context("write .env")
}

fn load_env_file() -> anyhow::Result<BTreeMap<String, String>> {
    let text = match std::fs::read_to_string(workspace().join(".env")) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            bail!("missing .env; run cargo run -p rt-dev -- setup")
        }
        Err(error) => return Err(error).context("open .env"),
    };
    let mut values = env_file::parse(&text).context("parse .env")?;
    values.retain(|key, _| std::env::var_os(key).is_none());
    Ok(values)
}

fn cargo_with_env_file(args: &[&str]) -> anyhow::Result<()> {
    execute("cargo", args, &load_env_file()?)
}

fn test() -> anyhow::Result<()> {
    let compose = |rest: &[&str]| {
        let mut args = vec![
            "compose",
            "--env-file",
            "compose.test.env",
            "-f",
            "compose.test.yaml",
        ];
        args.extend_from_slice(rest);
        execute("docker", &args, &BTreeMap::new())
    };
    let down = || compose(&["down", "--volumes", "--remove-orphans"]);
    down()?;
    let outcome = (|| {
        compose(&["up", "--detach", "--wait"])?;
        compose(&[
            "exec",
            "-T",
            "postgres",
            "psql",
            "--username",
            "postgres",
            "--dbname",
            "realtalk_test",
            "--set",
            "ON_ERROR_STOP=1",
            "--file",
            "/realtalk/db/test/001_local_roles.sql",
        ])?;
        let overrides = test_environment();
        execute(
            "cargo",
            &["run", "-p", "rt-migrate", "--", "up"],
            &overrides,
        )?;
        execute("cargo", &["test", "--workspace"], &overrides)
    })();
    let cleanup = down();
    outcome.and(cleanup)
}

fn test_environment() -> BTreeMap<String, String> {
    [
        ("DATABASE_URL", TEST_DATABASE_URL),
        ("MIGRATION_DATABASE_URL", TEST_MIGRATION_DATABASE_URL),
        ("TEST_DATABASE_URL", TEST_DATABASE_URL),
        ("TEST_MIGRATION_DATABASE_URL", TEST_MIGRATION_DATABASE_URL),
        ("TEST_SUPERUSER_DATABASE_URL", TEST_SUPERUSER_DATABASE_URL),
        ("DB_EXPECTED_ROLE", "realtalk_app"),
        ("DB_EXPECTED_MIGRATOR_ROLE", "realtalk_migrator"),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect()
}

fn execute(name: &str, args: &[&str], env: &BTreeMap<String, String>) -> anyhow::Result<()> {
    let status = Command::new(name)
        .args(args)
        .envs(env)
        .current_dir(workspace())
        .status()
        .with_context(|| format!("{name} failed"))?;
    anyhow::ensure!(status.success(), "{name} failed: {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_runs_only_ever_use_the_loopback_database() {
        let environment = test_environment();
        for key in [
            "DATABASE_URL",
            "MIGRATION_DATABASE_URL",
            "TEST_DATABASE_URL",
            "TEST_MIGRATION_DATABASE_URL",
            "TEST_SUPERUSER_DATABASE_URL",
        ] {
            assert!(environment[key].contains("@127.0.0.1:55432/"), "{key}");
        }
    }
}
