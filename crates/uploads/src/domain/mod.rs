mod config;
mod content;
mod listing_photo;

pub use config::{Config, picture_link_base};
pub use content::{ContentType, declared_image_type, is_https_link, sniff_image};
pub use listing_photo::{LISTING_PHOTO_MAX_WIDTH, compress_listing_photo};

pub const MAX_IMAGE_BYTES: i64 = 15 << 20;
pub const MAX_MIRRORED_IMAGE_BYTES: usize = 10 << 20;
pub const DEFAULT_REGION: &str = "auto";
pub const ARTICLE_IMAGE_ROUTE: &str = "/api/v1/article-images";
pub const MIRROR_KEY_PREFIX: &str = "articles";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct PictureRejected {
    pub reason: String,
}

impl PictureRejected {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    pub fn too_large() -> Self {
        Self::new("the picture is larger than 10 MB")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MirrorError {
    #[error(transparent)]
    Rejected(#[from] PictureRejected),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum ObjectError {
    #[error("article picture not found")]
    NotFound,
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum UploadsError {
    #[error("uploads not configured")]
    NotConfigured,
    #[error("{0}")]
    Invalid(String),
}
