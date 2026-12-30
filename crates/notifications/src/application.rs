pub(crate) mod reminders;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use rt_core::accounts::EmailDirectory;
use uuid::Uuid;

use crate::domain::{
    DEFAULT_DIGEST_WINDOW, DigestArticle, DigestResult, MAX_DIGEST_ARTICLES, PreferenceChange,
    Preferences, digest_body, digest_subject,
};

#[async_trait]
pub trait EmailSender: Send + Sync {
    async fn send_email(&self, to: &str, subject: &str, html_body: &str) -> anyhow::Result<()>;
}

#[async_trait]
pub trait PreferenceStore: Send + Sync {
    async fn preferences(&self, account_id: Uuid) -> anyhow::Result<Preferences>;
    async fn change_preferences(
        &self,
        account_id: Uuid,
        clerk_user_id: &str,
        change: PreferenceChange,
    ) -> anyhow::Result<Preferences>;
}

#[async_trait]
pub trait DigestArticles: Send + Sync {
    async fn unemailed(
        &self,
        since: DateTime<Utc>,
        limit: usize,
    ) -> anyhow::Result<Vec<DigestArticle>>;
    async fn mark_emailed(&self, ids: &[Uuid]) -> anyhow::Result<()>;
}

#[async_trait]
pub trait DigestRecipients: Send + Sync {
    async fn article_email_recipients(&self) -> anyhow::Result<Vec<String>>;
}

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

pub struct Digest {
    pub articles: Arc<dyn DigestArticles>,
    pub recipients: Arc<dyn DigestRecipients>,
    pub directory: Arc<dyn EmailDirectory>,
    pub sender: Arc<dyn EmailSender>,
    pub site_url: String,
    pub window: TimeDelta,
    pub dry_run: bool,
    pub now: Clock,
}

impl Digest {
    pub fn new(
        articles: Arc<dyn DigestArticles>,
        recipients: Arc<dyn DigestRecipients>,
        directory: Arc<dyn EmailDirectory>,
        sender: Arc<dyn EmailSender>,
        site_url: String,
        dry_run: bool,
    ) -> Self {
        Self {
            articles,
            recipients,
            directory,
            sender,
            site_url,
            window: DEFAULT_DIGEST_WINDOW,
            dry_run,
            now: Arc::new(Utc::now),
        }
    }

    pub async fn run(&self) -> (DigestResult, anyhow::Result<()>) {
        let mut result = DigestResult::default();
        let outcome = self.deliver(&mut result).await;
        (result, outcome)
    }

    async fn deliver(&self, result: &mut DigestResult) -> anyhow::Result<()> {
        let window = if self.window <= TimeDelta::zero() {
            DEFAULT_DIGEST_WINDOW
        } else {
            self.window
        };
        let articles = self
            .articles
            .unemailed((self.now)() - window, MAX_DIGEST_ARTICLES)
            .await
            .map_err(|error| anyhow::anyhow!("find unemailed articles: {error}"))?;
        result.articles = articles.len();
        if articles.is_empty() {
            return Ok(());
        }

        let recipients = self.recipients.article_email_recipients().await?;
        result.recipients = recipients.len();

        let subject = digest_subject(&articles);
        let body = digest_body(self.site_url.trim_end_matches('/'), &articles);
        for clerk_user_id in &recipients {
            let Some(address) = self.address_for(clerk_user_id).await else {
                result.skipped += 1;
                continue;
            };
            if self.dry_run {
                tracing::info!(
                    articles = articles.len(),
                    "Dry run: would send article digest"
                );
                result.sent += 1;
                continue;
            }
            if let Err(error) = self.sender.send_email(&address, &subject, &body).await {
                tracing::error!(error = %error, "Send article digest");
                result.failed += 1;
                continue;
            }
            result.sent += 1;
        }

        if self.dry_run {
            return Ok(());
        }
        let ids: Vec<Uuid> = articles.iter().map(|article| article.id).collect();
        self.articles
            .mark_emailed(&ids)
            .await
            .map_err(|error| anyhow::anyhow!("mark articles emailed: {error}"))
    }

    async fn address_for(&self, clerk_user_id: &str) -> Option<String> {
        match self.directory.verified_emails(clerk_user_id).await {
            Ok(addresses) => addresses.into_iter().next(),
            Err(error) => {
                tracing::warn!(error = %error, "Look up recipient email");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use chrono::TimeZone;

    use super::*;

    #[derive(Default)]
    struct FakeArticles {
        found: Vec<DigestArticle>,
        marked: Mutex<Option<Vec<Uuid>>>,
        since: Mutex<Option<DateTime<Utc>>>,
    }

    #[async_trait]
    impl DigestArticles for FakeArticles {
        async fn unemailed(
            &self,
            since: DateTime<Utc>,
            _: usize,
        ) -> anyhow::Result<Vec<DigestArticle>> {
            *self.since.lock().unwrap() = Some(since);
            Ok(self.found.clone())
        }

        async fn mark_emailed(&self, ids: &[Uuid]) -> anyhow::Result<()> {
            *self.marked.lock().unwrap() = Some(ids.to_vec());
            Ok(())
        }
    }

    struct FakeRecipients(Vec<String>);

    #[async_trait]
    impl DigestRecipients for FakeRecipients {
        async fn article_email_recipients(&self) -> anyhow::Result<Vec<String>> {
            Ok(self.0.clone())
        }
    }

    struct FakeDirectory(HashMap<String, Vec<String>>);

    #[async_trait]
    impl EmailDirectory for FakeDirectory {
        async fn verified_emails(&self, clerk_user_id: &str) -> anyhow::Result<Vec<String>> {
            Ok(self.0.get(clerk_user_id).cloned().unwrap_or_default())
        }
    }

    #[derive(Default)]
    struct FakeSender {
        sent: Mutex<Vec<(String, String, String)>>,
        fail_for: String,
    }

    #[async_trait]
    impl EmailSender for FakeSender {
        async fn send_email(&self, to: &str, subject: &str, body: &str) -> anyhow::Result<()> {
            anyhow::ensure!(to != self.fail_for, "resend down");
            self.sent
                .lock()
                .unwrap()
                .push((to.into(), subject.into(), body.into()));
            Ok(())
        }
    }

    fn article(headline: &str, path: &str) -> DigestArticle {
        DigestArticle {
            id: Uuid::new_v4(),
            headline: headline.into(),
            dek: "Again.".into(),
            path: path.into(),
        }
    }

    struct Fixture {
        digest: Digest,
        articles: Arc<FakeArticles>,
        sender: Arc<FakeSender>,
    }

    fn fixture(
        found: Vec<DigestArticle>,
        recipients: &[&str],
        addresses: &[(&str, &str)],
        fail_for: &str,
    ) -> Fixture {
        let articles = Arc::new(FakeArticles {
            found,
            ..Default::default()
        });
        let sender = Arc::new(FakeSender {
            fail_for: fail_for.into(),
            ..Default::default()
        });
        let directory = FakeDirectory(
            addresses
                .iter()
                .map(|(user, address)| (user.to_string(), vec![address.to_string()]))
                .collect(),
        );
        let mut digest = Digest::new(
            articles.clone(),
            Arc::new(FakeRecipients(
                recipients.iter().map(|user| user.to_string()).collect(),
            )),
            Arc::new(directory),
            sender.clone(),
            "https://realtalk.test/".into(),
            false,
        );
        digest.now = Arc::new(|| Utc.with_ymd_and_hms(2026, 11, 18, 12, 0, 0).unwrap());
        Fixture {
            digest,
            articles,
            sender,
        }
    }

    #[tokio::test]
    async fn emails_only_members_with_a_verified_address() {
        let found = article("Rents rise", "/news/rents-rise");
        let setup = fixture(
            vec![found.clone()],
            &["user_a", "user_b"],
            &[("user_a", "a@example.com")],
            "",
        );
        let (result, outcome) = setup.digest.run().await;
        outcome.unwrap();
        assert_eq!((result.sent, result.skipped, result.failed), (1, 1, 0));
        let sent = setup.sender.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "a@example.com");
        assert_eq!(sent[0].1, "Rents rise");
        assert_eq!(*setup.articles.marked.lock().unwrap(), Some(vec![found.id]));
    }

    #[tokio::test]
    async fn body_links_to_articles_and_settings() {
        let setup = fixture(
            vec![article("A <b>", "/news/a")],
            &["user_a"],
            &[("user_a", "a@example.com")],
            "",
        );
        setup.digest.run().await.1.unwrap();
        let body = setup.sender.sent.lock().unwrap()[0].2.clone();
        assert_eq!(
            body,
            r#"<h2><a href="https://realtalk.test/news/a">A &lt;b&gt;</a></h2><p>Again.</p><p>You get these because Article emails is on in your settings. <a href="https://realtalk.test/me/settings/notify">Turn it off</a>.</p>"#
        );
    }

    #[tokio::test]
    async fn subject_counts_many_articles() {
        let setup = fixture(
            vec![article("One", "/1"), article("Two", "/2")],
            &["user_a"],
            &[("user_a", "a@example.com")],
            "",
        );
        setup.digest.run().await.1.unwrap();
        assert_eq!(
            setup.sender.sent.lock().unwrap()[0].1,
            "2 new articles on RealTalk"
        );
    }

    #[tokio::test]
    async fn does_nothing_without_new_articles_and_looks_back_one_window() {
        let setup = fixture(vec![], &["user_a"], &[("user_a", "a@example.com")], "");
        let (result, outcome) = setup.digest.run().await;
        outcome.unwrap();
        assert_eq!(result, DigestResult::default());
        assert!(setup.sender.sent.lock().unwrap().is_empty());
        assert!(setup.articles.marked.lock().unwrap().is_none());
        assert_eq!(
            *setup.articles.since.lock().unwrap(),
            Some(Utc.with_ymd_and_hms(2026, 11, 17, 12, 0, 0).unwrap())
        );
    }

    #[tokio::test]
    async fn dry_run_sends_and_marks_nothing() {
        let mut setup = fixture(
            vec![article("One", "/1")],
            &["user_a"],
            &[("user_a", "a@example.com")],
            "",
        );
        setup.digest.dry_run = true;
        let (result, outcome) = setup.digest.run().await;
        outcome.unwrap();
        assert_eq!(result.sent, 1);
        assert!(setup.sender.sent.lock().unwrap().is_empty());
        assert!(setup.articles.marked.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn counts_failed_sends_and_keeps_going() {
        let setup = fixture(
            vec![article("One", "/1")],
            &["user_a", "user_b"],
            &[("user_a", "a@example.com"), ("user_b", "b@example.com")],
            "a@example.com",
        );
        let (result, outcome) = setup.digest.run().await;
        outcome.unwrap();
        assert_eq!((result.failed, result.sent), (1, 1));
    }
}
