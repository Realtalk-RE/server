mod support;

use rt_core::db::{self, Config};
use sqlx::{AssertSqlSafe, PgPool, Postgres, Transaction};
use uuid::Uuid;

const ATTACKER: Uuid = Uuid::from_u128(0x11111111_1111_4111_8111_111111111111);
const VICTIM: Uuid = Uuid::from_u128(0x22222222_2222_4222_8222_222222222222);

async fn open(url: &str, role: &str, max_conns: u32) -> PgPool {
    db::open(&Config {
        url: url.to_string(),
        expected_role: role.to_string(),
        application_name: "realtalk-security-test".to_string(),
        max_conns,
        min_idle_conns: 0,
    })
    .await
    .expect("open test pool")
}

async fn run(pool: &PgPool, sql: String) -> Result<(), sqlx::Error> {
    sqlx::raw_sql(AssertSqlSafe(sql)).execute(pool).await?;
    Ok(())
}

async fn as_attacker(pool: &PgPool) -> Transaction<'static, Postgres> {
    db::user_tx(pool, ATTACKER).await.unwrap()
}

async fn create_attack_fixture(pool: &PgPool, app_role: &str) {
    let sql = format!(
        "
        DROP TABLE IF EXISTS app.security_attack_accounts;

        CREATE TABLE app.security_attack_accounts (
            id uuid PRIMARY KEY,
            owner_id uuid NOT NULL,
            email text NOT NULL UNIQUE CHECK (length(email) <= 320),
            secret text NOT NULL CHECK (length(secret) <= 1000)
        );

        CREATE INDEX security_attack_accounts_owner_idx
            ON app.security_attack_accounts (owner_id);

        ALTER TABLE app.security_attack_accounts ENABLE ROW LEVEL SECURITY;
        ALTER TABLE app.security_attack_accounts FORCE ROW LEVEL SECURITY;

        CREATE POLICY security_accounts_select ON app.security_attack_accounts
            FOR SELECT TO {app_role}
            USING (owner_id = app.current_user_id());
        CREATE POLICY security_accounts_insert ON app.security_attack_accounts
            FOR INSERT TO {app_role}
            WITH CHECK (owner_id = app.current_user_id());
        CREATE POLICY security_accounts_update ON app.security_attack_accounts
            FOR UPDATE TO {app_role}
            USING (owner_id = app.current_user_id())
            WITH CHECK (owner_id = app.current_user_id());
        CREATE POLICY security_accounts_delete ON app.security_attack_accounts
            FOR DELETE TO {app_role}
            USING (owner_id = app.current_user_id());

        GRANT SELECT, INSERT, UPDATE, DELETE
            ON app.security_attack_accounts TO {app_role};
        "
    );
    run(pool, sql).await.expect("create attack fixture");
}

async fn insert_row(pool: &PgPool, user: Uuid, email: &str, secret: &str) {
    let mut tx = db::user_tx(pool, user).await.unwrap();
    sqlx::query(
        "INSERT INTO app.security_attack_accounts (id, owner_id, email, secret)
         VALUES ($1, $1, $2, $3)",
    )
    .bind(user)
    .bind(email)
    .bind(secret)
    .execute(&mut *tx)
    .await
    .expect("insert attack fixture row");
    tx.commit().await.unwrap();
}

async fn visible_without_identity(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM app.security_attack_accounts")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn assert_cross_tenant_access_is_denied(pool: &PgPool) {
    let mut tx = as_attacker(pool).await;
    let secret: Option<String> =
        sqlx::query_scalar("SELECT secret FROM app.security_attack_accounts WHERE owner_id = $1")
            .bind(VICTIM)
            .fetch_optional(&mut *tx)
            .await
            .unwrap();
    assert_eq!(secret, None);
    let updated =
        sqlx::query("UPDATE app.security_attack_accounts SET secret = $1 WHERE owner_id = $2")
            .bind("stolen")
            .bind(VICTIM)
            .execute(&mut *tx)
            .await
            .unwrap();
    assert_eq!(updated.rows_affected(), 0);
    let deleted = sqlx::query("DELETE FROM app.security_attack_accounts WHERE owner_id = $1")
        .bind(VICTIM)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 0);
    tx.commit().await.unwrap();

    let mut tx = as_attacker(pool).await;
    let spoofed = sqlx::query(
        "INSERT INTO app.security_attack_accounts (id, owner_id, email, secret)
         VALUES ('33333333-3333-4333-8333-333333333333', $1, 'spoof@example.test', 'spoof')",
    )
    .bind(VICTIM)
    .execute(&mut *tx)
    .await;
    assert!(spoofed.is_err());
}

async fn assert_injection_payloads_remain_data(pool: &PgPool) {
    for payload in [
        "' OR true; --",
        "' UNION SELECT secret FROM app.security_attack_accounts --",
        "'; DROP TABLE app.security_attack_accounts; --",
        "victim@example.test'/*",
    ] {
        let mut tx = as_attacker(pool).await;
        let matched: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.security_attack_accounts WHERE email = $1",
        )
        .bind(payload)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(matched, 0, "{payload}");
        tx.commit().await.unwrap();
    }
}

async fn assert_the_app_role_cannot_escalate(pool: &PgPool, migrator_role: &str) {
    let mut tx = as_attacker(pool).await;
    sqlx::query("SET LOCAL row_security = off")
        .execute(&mut *tx)
        .await
        .unwrap();
    let bypass: Result<i64, _> =
        sqlx::query_scalar("SELECT count(*) FROM app.security_attack_accounts")
            .fetch_one(&mut *tx)
            .await;
    assert!(bypass.is_err());
    drop(tx);

    for attack in [
        format!("SET ROLE {migrator_role}"),
        "CREATE TABLE app.unauthorized_table (id integer)".to_string(),
        "ALTER TABLE app.security_attack_accounts DISABLE ROW LEVEL SECURITY".to_string(),
        "TRUNCATE app.security_attack_accounts".to_string(),
        "SELECT * FROM app.goose_db_version".to_string(),
    ] {
        assert!(run(pool, attack.clone()).await.is_err(), "{attack}");
    }
}

async fn assert_pooled_identity_is_scrubbed(pool: &PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    sqlx::query("SELECT set_config('app.user_id', $1, false)")
        .bind(ATTACKER.to_string())
        .execute(&mut *connection)
        .await
        .unwrap();
    sqlx::query("SET statement_timeout = 0")
        .execute(&mut *connection)
        .await
        .unwrap();
    drop(connection);

    assert_eq!(visible_without_identity(pool).await, 0);
    let timeout: String = sqlx::query_scalar("SHOW statement_timeout")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(timeout, "5s");
}

async fn assert_security_catalog(pool: &PgPool, app_role: &str, migrator_role: &str) {
    for role in [app_role, migrator_role] {
        let unsafe_attribute: bool = sqlx::query_scalar(
            "SELECT rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls
             FROM pg_roles WHERE rolname = $1::name",
        )
        .bind(role)
        .fetch_one(pool)
        .await
        .unwrap();
        assert!(!unsafe_attribute, "{role}");
    }

    let can_create: bool =
        sqlx::query_scalar("SELECT has_schema_privilege($1::name, 'app', 'CREATE')")
            .bind(app_role)
            .fetch_one(pool)
            .await
            .unwrap();
    assert!(!can_create);

    let tables = "SELECT count(*) FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = 'app' AND c.relkind IN ('r', 'p')";
    for (name, sql) in [
        (
            "app-owned tables",
            format!(
                "{tables} AND c.relowner = (SELECT oid FROM pg_roles WHERE rolname = '{app_role}')"
            ),
        ),
        (
            "tables without RLS",
            format!("{tables} AND c.relname <> 'goose_db_version' AND NOT c.relrowsecurity"),
        ),
        (
            "tables without forced RLS",
            format!("{tables} AND c.relname <> 'goose_db_version' AND NOT c.relforcerowsecurity"),
        ),
        (
            "tables without app policies",
            format!(
                "{tables} AND c.relname <> 'goose_db_version' AND NOT EXISTS (
                    SELECT 1 FROM pg_policy p
                    WHERE p.polrelid = c.oid
                      AND '{app_role}' = ANY (
                          SELECT rolname FROM pg_roles WHERE oid = ANY (p.polroles)
                      )
                )"
            ),
        ),
        (
            "PUBLIC table grants",
            "SELECT count(*) FROM information_schema.table_privileges
             WHERE table_schema = 'app' AND grantee = 'PUBLIC'"
                .to_string(),
        ),
    ] {
        let found: i64 = sqlx::query_scalar(AssertSqlSafe(sql))
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(found, 0, "{name}");
    }
}

#[tokio::test]
async fn database_security_boundary() {
    let Some([app_url, migration_url, app_role, migrator_role]) = support::environment([
        "TEST_DATABASE_URL",
        "TEST_MIGRATION_DATABASE_URL",
        "DB_EXPECTED_ROLE",
        "DB_EXPECTED_MIGRATOR_ROLE",
    ]) else {
        return;
    };
    let migrator = open(&migration_url, &migrator_role, 2).await;
    let app = open(&app_url, &app_role, 1).await;

    create_attack_fixture(&migrator, &app_role).await;
    insert_row(&app, ATTACKER, "attacker@example.test", "attacker-secret").await;
    insert_row(&app, VICTIM, "victim@example.test", "victim-secret").await;

    assert_eq!(visible_without_identity(&app).await, 0);
    assert_cross_tenant_access_is_denied(&app).await;
    assert_injection_payloads_remain_data(&app).await;
    assert_the_app_role_cannot_escalate(&app, &migrator_role).await;
    assert_pooled_identity_is_scrubbed(&app).await;
    assert_security_catalog(&migrator, &app_role, &migrator_role).await;

    run(
        &migrator,
        "DROP TABLE IF EXISTS app.security_attack_accounts".to_string(),
    )
    .await
    .unwrap();
}
