mod application;
mod domain;
mod integration;
mod storage;

pub use application::reminders::{DueReminders, ReminderMailer, ReminderStore, Reminders};
pub use application::{
    Clock, Digest, DigestArticles, DigestRecipients, EmailSender, PreferenceStore,
};
pub use domain::reminders::{
    DueReminder, Reminder, ReminderEmail, ReminderError, ReminderInput, ReminderRun,
};
pub use domain::{DigestArticle, DigestResult, PreferenceChange, Preferences};
pub use integration::http::{PreferencesHandler, routes};
pub use integration::reminders::reminder_routes;
pub use integration::resend::{Config, ResendEmailSender};
pub use storage::PostgresPreferenceStore;
pub use storage::reminders::PostgresReminderStore;
