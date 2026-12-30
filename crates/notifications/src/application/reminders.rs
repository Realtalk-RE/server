use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::accounts::EmailDirectory;
use tokio::time::MissedTickBehavior;
use uuid::Uuid;

use super::{Clock, EmailSender};
use crate::domain::reminders::{
    DueReminder, EMAIL_BATCH, MAX_REMINDERS, Reminder, ReminderEmail, ReminderError, ReminderInput,
    ReminderRun, reminder_body, reminder_subject, valid_id,
};

const CHECK_EVERY: Duration = Duration::from_secs(60);

#[async_trait]
pub trait ReminderStore: Send + Sync {
    async fn list(&self, account_id: Uuid, limit: i64) -> anyhow::Result<Vec<Reminder>>;
    async fn save(
        &self,
        account_id: Uuid,
        clerk_user_id: &str,
        reminder: &Reminder,
        limit: i64,
    ) -> anyhow::Result<bool>;
    async fn remove(&self, account_id: Uuid, id: &str) -> anyhow::Result<()>;
}

#[async_trait]
pub trait DueReminders: Send + Sync {
    async fn due(&self, now: DateTime<Utc>, limit: i64) -> anyhow::Result<Vec<DueReminder>>;
    async fn claim(
        &self,
        due: &DueReminder,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Option<ReminderEmail>>;
    async fn mark_emailed(&self, due: &DueReminder, now: DateTime<Utc>) -> anyhow::Result<()>;
}

pub struct Reminders {
    store: Arc<dyn ReminderStore>,
}

impl Reminders {
    pub fn new(store: Arc<dyn ReminderStore>) -> Self {
        Self { store }
    }

    pub async fn list(&self, account_id: Uuid) -> Result<Vec<Reminder>, ReminderError> {
        Ok(self.store.list(account_id, MAX_REMINDERS).await?)
    }

    pub async fn save(
        &self,
        account_id: Uuid,
        clerk_user_id: &str,
        id: &str,
        input: ReminderInput,
    ) -> Result<Reminder, ReminderError> {
        valid_id(id)?;
        let reminder = Reminder {
            id: id.to_string(),
            input: input.cleaned()?,
        };
        let saved = self
            .store
            .save(account_id, clerk_user_id, &reminder, MAX_REMINDERS)
            .await?;
        if !saved {
            return Err(ReminderError::TooMany);
        }
        Ok(reminder)
    }

    pub async fn remove(&self, account_id: Uuid, id: &str) -> Result<(), ReminderError> {
        valid_id(id)?;
        Ok(self.store.remove(account_id, id).await?)
    }
}

pub struct ReminderMailer {
    reminders: Arc<dyn DueReminders>,
    directory: Arc<dyn EmailDirectory>,
    sender: Arc<dyn EmailSender>,
    site_url: String,
    now: Clock,
}

impl ReminderMailer {
    pub fn new(
        reminders: Arc<dyn DueReminders>,
        directory: Arc<dyn EmailDirectory>,
        sender: Arc<dyn EmailSender>,
        site_url: &str,
    ) -> Self {
        Self {
            reminders,
            directory,
            sender,
            site_url: site_url.trim_end_matches('/').to_string(),
            now: Arc::new(Utc::now),
        }
    }

    pub async fn run(self) {
        let mut ticker = tokio::time::interval(CHECK_EVERY);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            match self.send_due().await {
                Ok(run) if run.due == 0 => {}
                Ok(run) => tracing::info!(
                    due = run.due,
                    sent = run.sent,
                    skipped = run.skipped,
                    failed = run.failed,
                    "Reminder emails"
                ),
                Err(error) => {
                    tracing::error!(error = %format!("{error:#}"), "Find due reminders");
                }
            }
        }
    }

    pub async fn send_due(&self) -> anyhow::Result<ReminderRun> {
        let due = self.reminders.due((self.now)(), EMAIL_BATCH).await?;
        let mut run = ReminderRun {
            due: due.len(),
            ..Default::default()
        };
        for reminder in &due {
            match self.send(reminder).await {
                Ok(true) => run.sent += 1,
                Ok(false) => run.skipped += 1,
                Err(error) => {
                    tracing::error!(error = %format!("{error:#}"), "Send reminder email");
                    run.failed += 1;
                }
            }
        }
        Ok(run)
    }

    async fn send(&self, due: &DueReminder) -> anyhow::Result<bool> {
        let Some(email) = self.reminders.claim(due, (self.now)()).await? else {
            return Ok(false);
        };
        let addresses = self.directory.verified_emails(&email.clerk_user_id).await?;
        let Some(address) = addresses.first() else {
            self.reminders.mark_emailed(due, (self.now)()).await?;
            return Ok(false);
        };
        self.sender
            .send_email(
                address,
                &reminder_subject(&email),
                &reminder_body(&self.site_url, &email),
            )
            .await?;
        self.reminders.mark_emailed(due, (self.now)()).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct FakeReminders {
        due: Vec<DueReminder>,
        email: Option<ReminderEmail>,
        emailed: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl DueReminders for FakeReminders {
        async fn due(&self, _: DateTime<Utc>, _: i64) -> anyhow::Result<Vec<DueReminder>> {
            Ok(self.due.clone())
        }

        async fn claim(
            &self,
            _: &DueReminder,
            _: DateTime<Utc>,
        ) -> anyhow::Result<Option<ReminderEmail>> {
            Ok(self.email.clone())
        }

        async fn mark_emailed(&self, due: &DueReminder, _: DateTime<Utc>) -> anyhow::Result<()> {
            self.emailed.lock().unwrap().push(due.id.clone());
            Ok(())
        }
    }

    struct FakeDirectory(Vec<String>);

    #[async_trait]
    impl EmailDirectory for FakeDirectory {
        async fn verified_emails(&self, _: &str) -> anyhow::Result<Vec<String>> {
            Ok(self.0.clone())
        }
    }

    #[derive(Default)]
    struct FakeSender {
        sent: Mutex<Vec<(String, String, String)>>,
        down: bool,
    }

    #[async_trait]
    impl EmailSender for FakeSender {
        async fn send_email(&self, to: &str, subject: &str, body: &str) -> anyhow::Result<()> {
            anyhow::ensure!(!self.down, "resend down");
            self.sent
                .lock()
                .unwrap()
                .push((to.into(), subject.into(), body.into()));
            Ok(())
        }
    }

    fn call_the_agent() -> ReminderEmail {
        ReminderEmail {
            clerk_user_id: "user_a".into(),
            title: "Call <Ana>\nabout the roof".into(),
            place: "12 Elm St, Phoenix".into(),
            href: "/watchlist?home=a&b=1".into(),
        }
    }

    async fn run(
        email: Option<ReminderEmail>,
        addresses: &[&str],
        down: bool,
    ) -> (ReminderRun, Arc<FakeReminders>, Arc<FakeSender>) {
        let reminders = Arc::new(FakeReminders {
            due: vec![DueReminder {
                account_id: Uuid::nil(),
                id: "r1".into(),
            }],
            email,
            ..Default::default()
        });
        let sender = Arc::new(FakeSender {
            down,
            ..Default::default()
        });
        let mailer = ReminderMailer::new(
            reminders.clone(),
            Arc::new(FakeDirectory(
                addresses.iter().map(ToString::to_string).collect(),
            )),
            sender.clone(),
            "https://web.test/",
        );
        (mailer.send_due().await.unwrap(), reminders, sender)
    }

    #[tokio::test]
    async fn a_due_reminder_is_emailed_with_a_link_to_the_home() {
        let (run, reminders, sender) = run(Some(call_the_agent()), &["a@example.com"], false).await;
        assert_eq!((run.sent, run.skipped, run.failed), (1, 0, 0));
        assert_eq!(*reminders.emailed.lock().unwrap(), ["r1"]);
        let sent = sender.sent.lock().unwrap();
        assert_eq!(sent[0].0, "a@example.com");
        assert_eq!(sent[0].1, "Reminder: Call <Ana> about the roof");
        assert!(sent[0].2.contains("Call &lt;Ana&gt;"));
        assert!(
            sent[0]
                .2
                .contains(r#"href="https://web.test/watchlist?home=a&amp;b=1""#)
        );
        assert!(sent[0].2.contains("https://web.test/me/settings/notify"));
    }

    #[tokio::test]
    async fn a_reminder_claimed_elsewhere_is_not_sent_twice() {
        let (run, reminders, sender) = run(None, &["a@example.com"], false).await;
        assert_eq!((run.sent, run.skipped), (0, 1));
        assert!(sender.sent.lock().unwrap().is_empty());
        assert!(reminders.emailed.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_send_is_left_to_retry() {
        let (run, reminders, _) = run(Some(call_the_agent()), &["a@example.com"], true).await;
        assert_eq!(run.failed, 1);
        assert!(reminders.emailed.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_member_with_no_verified_address_is_skipped_for_good() {
        let (run, reminders, _) = run(Some(call_the_agent()), &[], false).await;
        assert_eq!(run.skipped, 1);
        assert_eq!(*reminders.emailed.lock().unwrap(), ["r1"]);
    }
}
