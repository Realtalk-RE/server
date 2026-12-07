#[path = "../../core/tests/support/mod.rs"]
mod support;

use rt_notifications::{DigestRecipients, PostgresPreferenceStore, PreferenceStore};

#[tokio::test]
async fn every_preference_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresPreferenceStore::new(database.pool.clone());
    let account = support::account(&database.pool).await;
    let clerk_user_id = support::unique("clerk");
    assert!(!store.article_emails(account).await.unwrap());

    store
        .set_article_emails(account, &clerk_user_id, true)
        .await
        .unwrap();
    assert!(store.article_emails(account).await.unwrap());
    let recipients = store.article_email_recipients().await.unwrap();
    assert!(recipients.contains(&clerk_user_id));

    store
        .set_article_emails(account, &clerk_user_id, false)
        .await
        .unwrap();
    assert!(!store.article_emails(account).await.unwrap());
    let recipients = store.article_email_recipients().await.unwrap();
    assert!(!recipients.contains(&clerk_user_id));
}
