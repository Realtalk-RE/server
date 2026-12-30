use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::escape_html;

pub const MAX_REMINDERS: i64 = 200;
pub const MAX_EMAIL_ATTEMPTS: i32 = 5;
pub const EMAIL_WINDOW: TimeDelta = TimeDelta::hours(24);
pub const EMAIL_RETRY_AFTER: TimeDelta = TimeDelta::minutes(10);
pub(crate) const EMAIL_BATCH: i64 = 100;

const MAX_ID: usize = 64;
const MAX_TEXT: usize = 300;
const MAX_HREF: usize = 1000;
const MAX_SUBJECT: usize = 120;

#[derive(Debug, thiserror::Error)]
pub enum ReminderError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("you can keep up to 200 reminders; finish some first")]
    TooMany,
    #[error(transparent)]
    Store(#[from] anyhow::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reminder {
    pub id: String,
    #[serde(flatten)]
    pub input: ReminderInput,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReminderInput {
    #[serde(default)]
    pub deal_key: String,
    pub title: String,
    #[serde(default)]
    pub place: String,
    #[serde(default)]
    pub href: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueReminder {
    pub account_id: Uuid,
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReminderEmail {
    pub clerk_user_id: String,
    pub title: String,
    pub place: String,
    pub href: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReminderRun {
    pub due: usize,
    pub sent: usize,
    pub skipped: usize,
    pub failed: usize,
}

fn fits(value: &str, limit: usize) -> bool {
    value.chars().count() <= limit && !value.contains('\0')
}

fn on_our_site(href: &str) -> bool {
    href.is_empty()
        || (href.starts_with('/') && !href.starts_with("//") && !href.starts_with("/\\"))
}

pub(crate) fn valid_id(id: &str) -> Result<(), ReminderError> {
    let known = id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if id.is_empty() || id.len() > MAX_ID || !known {
        return Err(ReminderError::Invalid("reminder id is not valid"));
    }
    Ok(())
}

impl ReminderInput {
    pub(crate) fn cleaned(mut self) -> Result<Self, ReminderError> {
        self.title = self.title.trim().to_string();
        self.place = self.place.trim().to_string();
        if self.title.is_empty() || !fits(&self.title, MAX_TEXT) {
            return Err(ReminderError::Invalid(
                "title must be 1 to 300 characters long",
            ));
        }
        if !fits(&self.place, MAX_TEXT) || !fits(&self.deal_key, MAX_TEXT) {
            return Err(ReminderError::Invalid(
                "place and deal_key can be up to 300 characters long",
            ));
        }
        if !fits(&self.href, MAX_HREF) || !on_our_site(&self.href) {
            return Err(ReminderError::Invalid("href must be a path on the site"));
        }
        Ok(self)
    }
}

pub(crate) fn reminder_subject(reminder: &ReminderEmail) -> String {
    let title: String = reminder
        .title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_SUBJECT)
        .collect();
    format!("Reminder: {title}")
}

pub(crate) fn reminder_body(site_url: &str, reminder: &ReminderEmail) -> String {
    let site = escape_html(site_url);
    let href = if reminder.href.is_empty() {
        "/watchlist"
    } else {
        &reminder.href
    };
    let place = if reminder.place.is_empty() {
        String::new()
    } else {
        format!("<p>{}</p>", escape_html(&reminder.place))
    };
    format!(
        r#"<h2>{}</h2>{place}<p><a href="{site}{}">Open it on RealTalk</a></p><p>You set this reminder on your Watchlist. <a href="{site}/me/settings/notify">Turn off reminder emails</a>.</p>"#,
        escape_html(&reminder.title),
        escape_html(href),
    )
}
