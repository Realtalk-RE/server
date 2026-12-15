use std::sync::Arc;

use async_trait::async_trait;
use rt_articles::{EditorCheck, Editors};
use rt_core::accounts::Viewer;
use rt_uploads::{ImageMirror, MirrorError};

pub struct SharedEditors(pub Arc<Editors>);

#[async_trait]
impl rt_ads::ReviewerCheck for SharedEditors {
    async fn allowed(&self, viewer: &Viewer) -> bool {
        EditorCheck::allowed(self.0.as_ref(), viewer).await
    }
}

#[async_trait]
impl rt_metering::EditorCheck for SharedEditors {
    async fn allowed(&self, viewer: &Viewer) -> bool {
        EditorCheck::allowed(self.0.as_ref(), viewer).await
    }
}

#[async_trait]
impl rt_traffic::Admins for SharedEditors {
    async fn allowed(&self, viewer: &Viewer) -> bool {
        EditorCheck::allowed(self.0.as_ref(), viewer).await
    }
}

pub struct ListingPhotoMirror(pub ImageMirror);

#[async_trait]
impl rt_listings::PhotoMirror for ListingPhotoMirror {
    async fn mirror_listing_photo(&self, source_url: &str) -> anyhow::Result<String> {
        Ok(self.0.mirror_listing_photo(source_url).await?)
    }

    async fn store_listing_photo(
        &self,
        body: Vec<u8>,
    ) -> Result<String, rt_listings::ListingError> {
        self.0
            .store_listing_photo(body)
            .await
            .map_err(|error| match error {
                MirrorError::Rejected(rejected) => {
                    rt_listings::ListingError::Invalid(rejected.reason)
                }
                MirrorError::Failed(error) => rt_listings::ListingError::Other(error),
            })
    }
}
