use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::domain::{Error, LINK_LIFETIME, guide_file};

#[async_trait]
pub trait LinkSigner: Send + Sync {
    async fn signed_link(
        &self,
        key: &str,
        download_name: &str,
        lifetime: Duration,
    ) -> anyhow::Result<String>;
}

pub struct GuideService {
    signer: Option<Arc<dyn LinkSigner>>,
}

impl GuideService {
    pub fn new(signer: Option<Arc<dyn LinkSigner>>) -> Self {
        Self { signer }
    }

    pub async fn download_link(&self, id: &str) -> Result<String, Error> {
        let file = guide_file(id).ok_or(Error::UnknownGuide)?;
        let signer = self.signer.as_ref().ok_or(Error::NotConfigured)?;
        Ok(signer.signed_link(file, file, LINK_LIFETIME).await?)
    }
}
