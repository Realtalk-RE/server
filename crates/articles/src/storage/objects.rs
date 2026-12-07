use async_trait::async_trait;
use rt_uploads::{ObjectError, S3Store};

use crate::application::ArticleImageReader;

#[async_trait]
impl ArticleImageReader for S3Store {
    async fn get_object(&self, key: &str) -> Result<(Vec<u8>, String), ObjectError> {
        S3Store::get_object(self, key).await
    }
}
