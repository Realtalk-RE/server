mod support;

use sqlx::PgPool;

const WRITES_OPEN_TO_EVERY_CALLER: &[&str] = &[
    "ad_events_insert",
    "article_revisions_insert",
    "articles_insert",
    "articles_update",
    "creator_posts_delete",
    "creator_posts_insert",
    "house_ad_events_insert",
    "page_visits_insert",
    "post_views_insert",
    "youtube_playlist_syncs_insert",
    "youtube_playlist_syncs_update",
    "youtube_playlist_videos_delete",
    "youtube_playlist_videos_insert",
    "youtube_videos_insert",
    "youtube_videos_update",
];

const ONE_ROW_PER_KEY: &[(&str, &str)] = &[
    ("accounts", "(clerk_user_id)"),
    ("profiles", "(handle)"),
    ("reactions", "(post_id, account_id)"),
    ("reposts", "(post_id, account_id)"),
    ("shares", "(post_id, account_id)"),
    ("poll_options", "(poll_id, id)"),
    ("poll_votes", "(poll_id, account_id)"),
    ("meter_uses", "(account_id, kind, period, item)"),
    ("deal_poll_votes", "(poll_id, account_id)"),
    ("managers", "(market, lower(name))"),
    ("manager_reviews", "(manager_id, author_id)"),
    ("shared_deals", "(token)"),
];

const CONSTRAINTS: &[(&str, &str)] = &[
    ("poll_votes", "FOREIGN KEY (poll_id, option_id)"),
    ("poll_votes", "poll_options(poll_id, id)"),
    ("listings", "listing_url ~ '^https://'"),
    ("shared_deals", "token ~ '^[A-Za-z0-9_-]{22,64}$'"),
    ("meter_uses", "EXTRACT(day FROM period) = (1)"),
];

const POLICY_RULES: &[(&str, &str, &str)] = &[
    ("price_reports", "price_reports_select", "author_id = "),
    (
        "deal_poll_votes",
        "deal_poll_votes_insert",
        "closes_at > now()",
    ),
    (
        "deal_poll_votes",
        "deal_poll_votes_update",
        "closes_at > now()",
    ),
    ("posts", "posts_insert", "status = 'published'"),
    ("shared_deals", "shared_deals_select", "expires_at > now()"),
];

const APPEND_ONLY: &[&str] = &["meter_uses", "shares", "polls", "poll_options"];

async fn migrator() -> Option<(PgPool, String)> {
    let [url, app_role] =
        support::environment(["TEST_MIGRATION_DATABASE_URL", "DB_EXPECTED_ROLE"])?;
    let pool = PgPool::connect(&url)
        .await
        .expect("connect to the test database");
    Some((pool, app_role))
}

#[tokio::test]
async fn member_writes_are_pinned_to_the_signed_in_account() {
    let Some((pool, app_role)) = migrator().await else {
        return;
    };
    let open: Vec<String> = sqlx::query_scalar(
        "SELECT policyname::text FROM pg_policies
         WHERE schemaname = 'app' AND cmd <> 'SELECT' AND $1::name = ANY (roles)
           AND position('current_user_id()' in
                        COALESCE(qual, '') || ' ' || COALESCE(with_check, '')) = 0
         ORDER BY policyname",
    )
    .bind(&app_role)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(open, WRITES_OPEN_TO_EVERY_CALLER);

    let foreign_reports: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_policies
         WHERE schemaname = 'app' AND tablename = 'price_reports' AND $1::name = ANY (roles)
           AND position('current_user_id()' in
                        COALESCE(qual, '') || ' ' || COALESCE(with_check, '')) = 0",
    )
    .bind(&app_role)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(foreign_reports, 0);
}

#[tokio::test]
async fn one_per_member_rules_are_unique_indexes() {
    let Some((pool, _)) = migrator().await else {
        return;
    };
    for (table, columns) in ONE_ROW_PER_KEY {
        let unique: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM pg_indexes
                WHERE schemaname = 'app' AND tablename = $1
                  AND indexdef LIKE 'CREATE UNIQUE INDEX %'
                  AND right(indexdef, length($2)) = $2
            )",
        )
        .bind(table)
        .bind(columns)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(unique, "{table} {columns}");
    }
}

#[tokio::test]
async fn data_rules_are_constraints_and_policies() {
    let Some((pool, _)) = migrator().await else {
        return;
    };
    for (table, fragment) in CONSTRAINTS {
        let present: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM pg_constraint
                WHERE conrelid = to_regclass('app.' || $1)
                  AND position($2 in pg_get_constraintdef(oid)) > 0
            )",
        )
        .bind(table)
        .bind(fragment)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(present, "{table}: {fragment}");
    }
    for (table, policy, fragment) in POLICY_RULES {
        let present: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM pg_policies
                WHERE schemaname = 'app' AND tablename = $1 AND policyname = $2
                  AND position($3 in COALESCE(qual, '') || ' ' || COALESCE(with_check, '')) > 0
            )",
        )
        .bind(table)
        .bind(policy)
        .bind(fragment)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(present, "{policy}: {fragment}");
    }
}

#[tokio::test]
async fn the_app_role_holds_no_elevated_table_grants() {
    let Some((pool, app_role)) = migrator().await else {
        return;
    };
    let elevated: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         CROSS JOIN unnest(ARRAY['TRUNCATE', 'REFERENCES', 'TRIGGER']) AS privilege
         WHERE n.nspname = 'app' AND c.relkind IN ('r', 'p')
           AND has_table_privilege($1::name, c.oid, privilege)",
    )
    .bind(&app_role)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(elevated, 0);

    for table in APPEND_ONLY {
        let editable: bool = sqlx::query_scalar(
            "SELECT has_table_privilege($1::name, to_regclass('app.' || $2), 'UPDATE')
                 OR has_table_privilege($1::name, to_regclass('app.' || $2), 'DELETE')",
        )
        .bind(&app_role)
        .bind(table)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!editable, "{table}");
    }
}
