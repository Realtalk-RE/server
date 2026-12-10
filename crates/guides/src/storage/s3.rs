use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use aws_sdk_s3::config::{BehaviorVersion, Builder, Credentials, Region};
use aws_sdk_s3::presigning::PresigningConfig;

use crate::application::LinkSigner;
use crate::domain::Config;

pub struct S3LinkSigner {
    bucket: String,
    client: aws_sdk_s3::Client,
}

impl S3LinkSigner {
    pub fn new(config: &Config) -> Self {
        let client_config = Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(config.region.clone()))
            .endpoint_url(config.endpoint.clone())
            .credentials_provider(Credentials::new(
                config.access_key_id.clone(),
                config.secret_access_key.clone(),
                None,
                None,
                "static",
            ))
            .build();
        Self {
            bucket: config.bucket.clone(),
            client: aws_sdk_s3::Client::from_conf(client_config),
        }
    }
}

#[async_trait]
impl LinkSigner for S3LinkSigner {
    async fn signed_link(
        &self,
        key: &str,
        download_name: &str,
        lifetime: Duration,
    ) -> anyhow::Result<String> {
        let presigned = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .response_content_type("application/pdf")
            .response_content_disposition(format!("attachment; filename=\"{download_name}\""))
            .presigned(PresigningConfig::expires_in(lifetime)?)
            .await
            .with_context(|| format!("presign {key}"))?;
        Ok(presigned.uri().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn links_are_signed_for_the_guide_and_expire() {
        let signer = S3LinkSigner::new(&Config {
            endpoint: "https://t3.storageapi.test".to_string(),
            bucket: "guides-test".to_string(),
            region: "auto".to_string(),
            access_key_id: "key".to_string(),
            secret_access_key: "secret".to_string(),
        });
        let link = signer
            .signed_link(
                "sold-ultimate-guide.pdf",
                "sold-ultimate-guide.pdf",
                Duration::from_secs(300),
            )
            .await
            .unwrap();
        assert!(link.starts_with("https://"));
        assert!(link.contains("sold-ultimate-guide.pdf"));
        assert!(link.contains("X-Amz-Expires=300"));
        assert!(link.contains("X-Amz-Signature="));
        assert!(!link.contains("secret"));
    }
}
