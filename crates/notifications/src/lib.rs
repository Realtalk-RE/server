mod application;
mod domain;
mod integration;
mod storage;

pub use application::{
    Clock, Digest, DigestArticles, DigestRecipients, EmailSender, PreferenceStore,
};
pub use domain::{DigestArticle, DigestResult};
pub use integration::http::{PreferencesHandler, routes};
pub use integration::resend::{Config, ResendEmailSender};
pub use storage::PostgresPreferenceStore;
