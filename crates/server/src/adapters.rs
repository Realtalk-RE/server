use std::sync::Arc;

use async_trait::async_trait;
use rt_articles::{EditorCheck, Editors};
use rt_core::accounts::Viewer;
use rt_uploads::ImageMirror;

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

pub struct ListingPhotoMirror(pub ImageMirror);

#[async_trait]
impl rt_listings::PhotoMirror for ListingPhotoMirror {
    async fn mirror_listing_photo(&self, source_url: &str) -> anyhow::Result<String> {
        Ok(self.0.mirror_listing_photo(source_url).await?)
    }
}
