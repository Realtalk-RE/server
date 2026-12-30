#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::{DateTime, SubsecRound, TimeDelta, Utc};
use rt_notifications::{
    DigestRecipients, DueReminder, DueReminders, PostgresPreferenceStore, PostgresReminderStore,
    PreferenceChange, PreferenceStore, Preferences, Reminder, ReminderInput, ReminderStore,
};
use uuid::Uuid;

const LIMIT: i64 = 200;

fn articles(on: bool) -> PreferenceChange {
    PreferenceChange {
        article_emails: Some(on),
        reminder_emails: None,
    }
}

fn reminder(id: &str, at: DateTime<Utc>) -> Reminder {
    Reminder {
        id: id.into(),
        input: ReminderInput {
            deal_key: "property:12 elm st".into(),
            title: "Call Ana".into(),
            place: "12 Elm St".into(),
            href: "/watchlist?home=1".into(),
            at,
        },
    }
}

async fn is_due(store: &PostgresReminderStore, account_id: Uuid, now: DateTime<Utc>) -> bool {
    store
        .due(now, 1000)
        .await
        .unwrap()
        .iter()
        .any(|due| due.account_id == account_id)
}

#[tokio::test]
async fn every_preference_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresPreferenceStore::new(database.pool.clone());
    let account = support::account(&database.pool).await;
    let clerk_user_id = support::unique("clerk");
    assert_eq!(
        store.preferences(account).await.unwrap(),
        Preferences::default()
    );

    let saved = store
        .change_preferences(account, &clerk_user_id, articles(true))
        .await
        .unwrap();
    assert!(saved.article_emails && saved.reminder_emails);
    let recipients = store.article_email_recipients().await.unwrap();
    assert!(recipients.contains(&clerk_user_id));

    let reminders_off = PreferenceChange {
        article_emails: None,
        reminder_emails: Some(false),
    };
    store
        .change_preferences(account, &clerk_user_id, reminders_off)
        .await
        .unwrap();
    let kept = store.preferences(account).await.unwrap();
    assert!(kept.article_emails && !kept.reminder_emails);

    store
        .change_preferences(account, &clerk_user_id, articles(false))
        .await
        .unwrap();
    let recipients = store.article_email_recipients().await.unwrap();
    assert!(!recipients.contains(&clerk_user_id));
}

#[tokio::test]
async fn a_due_reminder_is_claimed_once_and_again_when_it_moves() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresReminderStore::new(database.pool.clone());
    let account = support::account(&database.pool).await;
    let now = Utc::now().trunc_subsecs(0);
    let due = DueReminder {
        account_id: account,
        id: "r1".into(),
    };

    let later = reminder("r1", now + TimeDelta::hours(1));
    assert!(store.save(account, "user_1", &later, LIMIT).await.unwrap());
    assert!(!is_due(&store, account, now).await);
    assert_eq!(store.claim(&due, now).await.unwrap(), None);

    let ready = reminder("r1", now - TimeDelta::minutes(5));
    assert!(store.save(account, "user_1", &ready, LIMIT).await.unwrap());
    assert_eq!(
        store.list(account, LIMIT).await.unwrap(),
        std::slice::from_ref(&ready)
    );
    assert!(is_due(&store, account, now).await);
    let claimed = store.claim(&due, now).await.unwrap().unwrap();
    assert_eq!(claimed.clerk_user_id, "user_1");
    assert_eq!(store.claim(&due, now).await.unwrap(), None);
    assert!(!is_due(&store, account, now).await);
    assert!(is_due(&store, account, now + TimeDelta::minutes(10)).await);

    store.mark_emailed(&due, now).await.unwrap();
    assert!(!is_due(&store, account, now + TimeDelta::minutes(10)).await);
    assert!(store.save(account, "user_1", &ready, LIMIT).await.unwrap());
    assert!(!is_due(&store, account, now + TimeDelta::minutes(10)).await);

    let moved = reminder("r1", now - TimeDelta::minutes(1));
    assert!(store.save(account, "user_1", &moved, LIMIT).await.unwrap());
    assert!(is_due(&store, account, now).await);
    assert!(!is_due(&store, account, now + TimeDelta::hours(25)).await);

    store.remove(account, "r1").await.unwrap();
    assert!(store.list(account, LIMIT).await.unwrap().is_empty());
}

#[tokio::test]
async fn reminder_emails_stay_off_once_turned_off() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresReminderStore::new(database.pool.clone());
    let preferences = PostgresPreferenceStore::new(database.pool.clone());
    let account = support::account(&database.pool).await;
    let now = Utc::now().trunc_subsecs(0);
    let ready = reminder("r1", now - TimeDelta::minutes(5));
    store.save(account, "user_1", &ready, LIMIT).await.unwrap();
    assert!(is_due(&store, account, now).await);
    let off = PreferenceChange {
        article_emails: None,
        reminder_emails: Some(false),
    };
    preferences
        .change_preferences(account, "user_1", off)
        .await
        .unwrap();
    assert!(!is_due(&store, account, now).await);
}

#[tokio::test]
async fn reminders_are_private_and_limited() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresReminderStore::new(database.pool.clone());
    let owner = support::account(&database.pool).await;
    let stranger = support::account(&database.pool).await;
    let at = Utc::now().trunc_subsecs(0);
    let first = reminder("a", at);
    assert!(store.save(owner, "user_1", &first, 1).await.unwrap());
    assert!(store.save(owner, "user_1", &first, 1).await.unwrap());
    assert!(
        !store
            .save(owner, "user_1", &reminder("b", at), 1)
            .await
            .unwrap()
    );
    store.remove(stranger, "a").await.unwrap();
    assert!(store.list(stranger, LIMIT).await.unwrap().is_empty());
    assert_eq!(store.list(owner, LIMIT).await.unwrap().len(), 1);
}
