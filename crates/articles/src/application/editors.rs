use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use rt_core::accounts::{EmailDirectory, Viewer, deterministic_id};
use uuid::Uuid;

use crate::domain::ReviewConfig;

const EDITOR_CACHE_MINUTES: i64 = 10;

#[async_trait]
pub trait EditorCheck: Send + Sync {
    async fn allowed(&self, viewer: &Viewer) -> bool;
}

type Clock = Box<dyn Fn() -> DateTime<Utc> + Send + Sync>;

pub struct Editors {
    ids: HashSet<Uuid>,
    emails: HashSet<String>,
    directory: Option<Arc<dyn EmailDirectory>>,
    now: Clock,
    cache: Mutex<HashMap<String, (bool, DateTime<Utc>)>>,
}

impl Editors {
    pub fn new(config: &ReviewConfig, directory: Option<Arc<dyn EmailDirectory>>) -> Self {
        Self {
            ids: config
                .reviewer_clerk_ids
                .iter()
                .filter_map(|id| deterministic_id(id))
                .collect(),
            emails: config
                .editor_emails
                .iter()
                .map(|email| email.trim().to_lowercase())
                .collect(),
            directory,
            now: Box::new(Utc::now),
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_clock(mut self, now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.now = Box::new(now);
        self
    }
}

#[async_trait]
impl EditorCheck for Editors {
    async fn allowed(&self, viewer: &Viewer) -> bool {
        let Some(account_id) = viewer.user_id() else {
            return false;
        };
        if self.ids.contains(&account_id) {
            return true;
        }
        let (Some(clerk_user_id), Some(directory)) = (viewer.clerk_user_id(), &self.directory)
        else {
            return false;
        };
        if self.emails.is_empty() {
            return false;
        }
        let now = (self.now)();
        let cached = self
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(clerk_user_id)
            .copied();
        if let Some((allowed, expires)) = cached
            && now < expires
        {
            return allowed;
        }
        let emails = match directory.verified_emails(clerk_user_id).await {
            Ok(emails) => emails,
            Err(error) => {
                tracing::error!(error = %format!("{error:#}"), "Look up editor emails");
                return false;
            }
        };
        let allowed = emails
            .iter()
            .any(|email| self.emails.contains(&email.to_lowercase()));
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                clerk_user_id.to_string(),
                (allowed, now + TimeDelta::minutes(EDITOR_CACHE_MINUTES)),
            );
        allowed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

    use rt_core::accounts::Identity;

    use super::*;

    #[derive(Default)]
    struct Directory {
        calls: AtomicUsize,
        down: AtomicBool,
    }

    #[async_trait]
    impl EmailDirectory for Directory {
        async fn verified_emails(&self, _: &str) -> anyhow::Result<Vec<String>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            anyhow::ensure!(!self.down.load(Ordering::SeqCst), "clerk is down");
            Ok(vec!["David@Example.com".to_string()])
        }
    }

    fn viewer(clerk_user_id: &str) -> Viewer {
        Viewer(Some(Identity {
            user_id: deterministic_id(clerk_user_id).unwrap(),
            clerk_user_id: clerk_user_id.to_string(),
        }))
    }

    fn config(ids: &[&str], emails: &[&str]) -> ReviewConfig {
        ReviewConfig {
            reviewer_clerk_ids: ids.iter().map(|id| id.to_string()).collect(),
            editor_emails: emails.iter().map(|email| email.to_string()).collect(),
        }
    }

    #[tokio::test]
    async fn listed_accounts_are_editors_without_a_lookup() {
        let directory = Arc::new(Directory::default());
        let editors = Editors::new(&config(&["user_a"], &[]), Some(directory.clone()));
        assert!(editors.allowed(&viewer("user_a")).await);
        assert!(!editors.allowed(&viewer("user_b")).await);
        assert!(!editors.allowed(&Viewer(None)).await);
        assert_eq!(directory.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn email_answers_are_cached_for_ten_minutes_and_failures_are_not() {
        let directory = Arc::new(Directory::default());
        let minutes = Arc::new(AtomicI64::new(0));
        let clock = minutes.clone();
        let start = Utc::now();
        let editors = Editors::new(
            &config(&[], &["david@example.com"]),
            Some(directory.clone()),
        )
        .with_clock(move || start + TimeDelta::minutes(clock.load(Ordering::SeqCst)));
        directory.down.store(true, Ordering::SeqCst);
        assert!(!editors.allowed(&viewer("user_c")).await);
        directory.down.store(false, Ordering::SeqCst);
        assert!(editors.allowed(&viewer("user_c")).await);
        minutes.store(9, Ordering::SeqCst);
        assert!(editors.allowed(&viewer("user_c")).await);
        assert_eq!(directory.calls.load(Ordering::SeqCst), 2);
        minutes.store(10, Ordering::SeqCst);
        assert!(editors.allowed(&viewer("user_c")).await);
        assert_eq!(directory.calls.load(Ordering::SeqCst), 3);
    }
}
