use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, bail};
use tokio::signal::unix::{SignalKind, signal};

const CONTAINER: &str = "realtalk-mock-pg";
const DATABASE: &str = "realtalk_mock";
const IMAGE: &str = "postgres:17-alpine";
const PUBLISHED_PORT: &str = "127.0.0.1:55433:5432";
const READY_ATTEMPTS: u32 = 60;
const READY_INTERVAL: Duration = Duration::from_millis(500);
const INHERITED: [&str; 5] = ["PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME", "TMPDIR"];
const YOUTUBE_KEY: &str = "YOUTUBE_API_KEY";
const ENVIRONMENT: [(&str, &str); 14] = [
    (
        "DATABASE_URL",
        "postgres://realtalk_app:realtalk_app_test@127.0.0.1:55433/realtalk_mock?sslmode=disable",
    ),
    (
        "MIGRATION_DATABASE_URL",
        "postgres://realtalk_migrator:realtalk_migrator_test@127.0.0.1:55433/realtalk_mock?sslmode=disable",
    ),
    ("DB_EXPECTED_ROLE", "realtalk_app"),
    ("DB_EXPECTED_MIGRATOR_ROLE", "realtalk_migrator"),
    ("PORT", "8090"),
    ("BASE_URL", "http://localhost:8090"),
    ("SITE_URL", "http://localhost:5200"),
    ("ALLOWED_ORIGINS", r#"["http://localhost:5200"]"#),
    ("CLERK_SECRET_KEY", "mock"),
    ("STRIPE_SECRET_KEY", "mock"),
    ("STRIPE_WEBHOOK_SECRET", "mock"),
    ("RESEND_API_KEY", "mock"),
    ("RESEND_FROM_ADDRESS", "mock@example.com"),
    ("YOUTUBE_CHANNEL_ID", "UCIjA0OsOnhxNI520ENsW8Yw"),
];

pub fn run(workspace: &Path, saved: &BTreeMap<String, String>) -> anyhow::Result<()> {
    remove_container();
    let outcome = start(workspace, &podcast_key(saved));
    remove_container();
    outcome
}

fn start(workspace: &Path, podcast_key: &BTreeMap<String, String>) -> anyhow::Result<()> {
    if podcast_key.is_empty() {
        println!("No {YOUTUBE_KEY} found; podcasts will be empty");
    }
    start_database(workspace)?;
    run_sql("/realtalk/db/test/001_local_roles.sql")?;
    succeed(isolated_cargo(
        workspace,
        &["run", "-p", "rt-migrate", "--", "up"],
    ))?;
    run_sql("/realtalk/db/mock/articles.sql")?;
    run_sql("/realtalk/db/mock/creators.sql")?;
    let mut server = isolated_cargo(workspace, &["run", "-p", "rt-server"]);
    server.envs(podcast_key);
    serve(server)
}

fn start_database(workspace: &Path) -> anyhow::Result<()> {
    let files = workspace.join("db").canonicalize().context("find db")?;
    let mount = format!(
        "type=bind,source={},target=/realtalk/db,readonly",
        files.display()
    );
    let database = format!("POSTGRES_DB={DATABASE}");
    succeed(container(&[
        "run",
        "--detach",
        "--name",
        CONTAINER,
        "--env",
        &database,
        "--env",
        "POSTGRES_PASSWORD=local_mock_admin",
        "--publish",
        PUBLISHED_PORT,
        "--tmpfs",
        "/var/lib/postgresql/data",
        "--mount",
        &mount,
        IMAGE,
    ]))?;
    for _ in 0..READY_ATTEMPTS {
        if database_is_ready() {
            return Ok(());
        }
        std::thread::sleep(READY_INTERVAL);
    }
    bail!("the mock database did not start")
}

fn database_is_ready() -> bool {
    quiet(container(&[
        "exec",
        CONTAINER,
        "pg_isready",
        "--host",
        "127.0.0.1",
        "--username",
        "postgres",
        "--dbname",
        DATABASE,
    ]))
}

fn run_sql(file: &str) -> anyhow::Result<()> {
    succeed(container(&[
        "exec",
        CONTAINER,
        "psql",
        "--quiet",
        "--username",
        "postgres",
        "--dbname",
        DATABASE,
        "--set",
        "ON_ERROR_STOP=1",
        "--file",
        file,
    ]))
}

fn remove_container() {
    quiet(container(&["delete", "--force", CONTAINER]));
}

fn container(args: &[&str]) -> Command {
    let mut command = Command::new("container");
    command.args(args);
    command
}

fn quiet(mut command: Command) -> bool {
    command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn succeed(mut command: Command) -> anyhow::Result<()> {
    let name = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .with_context(|| format!("{name} failed to start"))?;
    anyhow::ensure!(status.success(), "{name} failed: {status}");
    Ok(())
}

fn isolated_environment() -> BTreeMap<String, String> {
    INHERITED
        .into_iter()
        .filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?)))
        .chain(
            ENVIRONMENT
                .into_iter()
                .map(|(name, value)| (name.to_string(), value.to_string())),
        )
        .collect()
}

fn podcast_key(saved: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    saved
        .get_key_value(YOUTUBE_KEY)
        .filter(|(_, value)| !value.trim().is_empty())
        .map(|(name, value)| (name.clone(), value.clone()))
        .into_iter()
        .collect()
}

fn isolated_cargo(workspace: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("cargo");
    command
        .args(args)
        .env_clear()
        .envs(isolated_environment())
        .current_dir(workspace);
    command
}

#[tokio::main(flavor = "current_thread")]
async fn serve(command: Command) -> anyhow::Result<()> {
    let mut interrupt = signal(SignalKind::interrupt()).context("listen for interrupt")?;
    let mut terminate = signal(SignalKind::terminate()).context("listen for terminate")?;
    let mut server = tokio::process::Command::from(command)
        .spawn()
        .context("start the mock server")?;
    tokio::select! {
        status = server.wait() => {
            let status = status.context("wait for the mock server")?;
            anyhow::ensure!(status.success(), "the mock server stopped: {status}");
        }
        _ = interrupt.recv() => server.kill().await.context("stop the mock server")?,
        _ = terminate.recv() => server.kill().await.context("stop the mock server")?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_runs_only_ever_use_the_loopback_database() {
        let environment = isolated_environment();
        for key in ["DATABASE_URL", "MIGRATION_DATABASE_URL"] {
            assert!(
                environment[key].contains("@127.0.0.1:55433/realtalk_mock"),
                "{key}"
            );
        }
    }

    #[test]
    fn only_the_podcast_key_is_taken_from_saved_settings() {
        let saved = [
            (YOUTUBE_KEY, "video"),
            ("DATABASE_URL", "postgres://production"),
            ("CLERK_SECRET_KEY", "live"),
            ("STRIPE_SECRET_KEY", "live"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .into();
        let expected = [(YOUTUBE_KEY.to_string(), "video".to_string())].into();
        assert_eq!(podcast_key(&saved), expected);
        assert!(podcast_key(&BTreeMap::new()).is_empty());
    }

    #[test]
    fn mock_runs_pass_on_no_other_shell_variables() {
        for name in isolated_environment().keys() {
            let expected = INHERITED.contains(&name.as_str())
                || ENVIRONMENT.iter().any(|(known, _)| known == name);
            assert!(expected, "{name}");
        }
    }
}
