mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use sqlx::PgPool;
use uuid::Uuid;

fn run_script(script: &str, backup_dir: Option<&Path>, args: &[&str]) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts")
        .join(script);
    let mut command = Command::new(path);
    command.args(args);
    if let Some(directory) = backup_dir {
        command.env("BACKUP_DIR", directory);
    }
    let output = command.output().expect("run script");
    assert!(
        output.status.success(),
        "{script} failed: {}\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn only_dump_file(directory: &Path) -> PathBuf {
    let files: Vec<PathBuf> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    files[0].clone()
}

async fn marker_exists(pool: &PgPool, marker: &str) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM app.accounts WHERE clerk_user_id = $1)")
        .bind(marker)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn policies_and_grants(pool: &PgPool) -> (i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM pg_policies WHERE schemaname = 'app'),
                (SELECT count(*) FROM information_schema.table_privileges
                 WHERE table_schema = 'app')",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn backup_and_restore_round_trip() {
    let Some([superuser_url]) = support::environment(["TEST_SUPERUSER_DATABASE_URL"]) else {
        return;
    };
    let pool = PgPool::connect(&superuser_url).await.unwrap();
    let marker = format!("backup-test-{}", Uuid::new_v4());
    sqlx::query("INSERT INTO app.accounts (id, clerk_user_id) VALUES (gen_random_uuid(), $1)")
        .bind(&marker)
        .execute(&pool)
        .await
        .unwrap();

    let protection = policies_and_grants(&pool).await;
    assert!(protection.0 > 0 && protection.1 > 0, "{protection:?}");

    let backup_dir = std::env::temp_dir().join(&marker);
    run_script("backup.sh", Some(&backup_dir), &[&superuser_url]);
    let dump = only_dump_file(&backup_dir);

    sqlx::query("DELETE FROM app.accounts WHERE clerk_user_id = $1")
        .bind(&marker)
        .execute(&pool)
        .await
        .unwrap();
    assert!(!marker_exists(&pool, &marker).await);

    run_script(
        "restore.sh",
        None,
        &[dump.to_str().unwrap(), &superuser_url],
    );
    assert!(marker_exists(&pool, &marker).await);
    assert_eq!(policies_and_grants(&pool).await, protection);

    std::fs::remove_dir_all(backup_dir).unwrap();
}
