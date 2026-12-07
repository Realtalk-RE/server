mod support;

use rt_core::accounts::{Account, AccountStore, PostgresAccountStore, deterministic_id};
use rt_core::db;
use uuid::Uuid;

#[tokio::test]
async fn ensure_provisions_an_account_once() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = PostgresAccountStore::new(pool.clone());
    let clerk_user_id = format!("clerk-{}", Uuid::new_v4());
    let account = Account {
        id: deterministic_id(&clerk_user_id).unwrap(),
        clerk_user_id: clerk_user_id.clone(),
    };

    store.ensure(&account).await.unwrap();
    store.ensure(&account).await.unwrap();

    let mut tx = db::user_tx(pool, account.id).await.unwrap();
    let stored: String = sqlx::query_scalar("SELECT clerk_user_id FROM app.accounts WHERE id = $1")
        .bind(account.id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(stored, clerk_user_id);

    let mut tx = db::user_tx(pool, Uuid::new_v4()).await.unwrap();
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM app.accounts WHERE id = $1")
        .bind(account.id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(visible, 0);
}
