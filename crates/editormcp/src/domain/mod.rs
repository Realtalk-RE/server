mod config;
mod refs;
mod texts;

use rt_articles::{EditorialError, Status};

pub use config::{Config, ConfigError, resource_metadata_url};
pub use refs::parse_article_ref;
pub use texts::{SERVER_INSTRUCTIONS, WRITING_GUIDE};

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("name the article by its id, slug or link")]
    NoArticleRef,
    #[error("revision_id is not a revision id")]
    BadRevisionRef,
    #[error("status must be published, pending_review or rejected")]
    InvalidStatus,
    #[error(
        "Couldn't copy the picture at {url} into storage: {reason}. Use another picture link, or leave the picture out."
    )]
    PictureNotCopied { url: String, reason: String },
    #[error(transparent)]
    Editorial(#[from] EditorialError),
}

impl ToolError {
    pub fn user_message(&self) -> String {
        match self {
            Self::Editorial(EditorialError::InvalidEdit(reason)) => reason.clone(),
            Self::Editorial(EditorialError::ArticleNotFound) => {
                "no article with that id or slug".to_string()
            }
            Self::Editorial(EditorialError::RevisionNotFound) => {
                "that revision isn't one of this article's".to_string()
            }
            Self::Editorial(_) => {
                "something went wrong on the RealTalk server; try again".to_string()
            }
            Self::NoArticleRef
            | Self::BadRevisionRef
            | Self::InvalidStatus
            | Self::PictureNotCopied { .. } => self.to_string(),
        }
    }
}

pub fn live_note(status: Status) -> &'static str {
    if status == Status::Published {
        "Saved. This article is published, so readers see the new version now."
    } else {
        "Saved. This article isn't published, so readers don't see it yet."
    }
}

pub fn status_note(status: Status) -> &'static str {
    match status {
        Status::Published => "Published. Readers can see it now.",
        Status::Rejected => "Rejected. It's off the site and out of the review queue.",
        Status::PendingReview => "Moved back to the review queue. Readers can't see it.",
    }
}
