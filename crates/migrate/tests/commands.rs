use std::process::Command;

const REQUIRED: [&str; 3] = [
    "TEST_MIGRATION_DATABASE_URL",
    "DB_EXPECTED_ROLE",
    "DB_EXPECTED_MIGRATOR_ROLE",
];

#[test]
fn status_up_and_version_run_against_the_test_database() {
    let [url, app_role, migrator_role] =
        REQUIRED.map(|name| std::env::var(name).unwrap_or_default());
    if url.is_empty() || app_role.is_empty() || migrator_role.is_empty() {
        eprintln!(
            "skipping database test: set {} through cargo run -p rt-dev -- test",
            REQUIRED.join(", ")
        );
        return;
    }
    for command in ["status", "up", "version"] {
        let status = Command::new(env!("CARGO_BIN_EXE_migrate"))
            .arg(command)
            .env("MIGRATION_DATABASE_URL", &url)
            .env("DB_EXPECTED_ROLE", &app_role)
            .env("DB_EXPECTED_MIGRATOR_ROLE", &migrator_role)
            .status()
            .expect("run migrate");
        assert!(status.success(), "migrate {command}: {status}");
    }
}
