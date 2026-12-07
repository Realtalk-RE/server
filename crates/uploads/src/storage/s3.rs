use async_trait::async_trait;
use aws_sdk_s3::config::{
    BehaviorVersion, Builder, Credentials, Region, RequestChecksumCalculation,
};
use aws_sdk_s3::error::DisplayErrorContext;
use aws_sdk_s3::primitives::ByteStream;

use crate::application::ObjectStore;
use crate::domain::{
    ARTICLE_IMAGE_ROUTE, Config, ContentType, MIRROR_KEY_PREFIX, ObjectError, UploadsError,
    picture_link_base,
};

pub struct S3Store {
    bucket: String,
    link_base: String,
    client: aws_sdk_s3::Client,
}

impl S3Store {
    pub fn new(config: &Config, link_base: impl Into<String>) -> Result<Self, UploadsError> {
        let required = [
            &config.endpoint,
            &config.bucket,
            &config.access_key_id,
            &config.secret_access_key,
        ];
        if required.iter().any(|value| value.is_empty()) {
            return Err(UploadsError::Invalid(
                "s3 endpoint, bucket and credentials are required".to_string(),
            ));
        }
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
            .force_path_style(config.force_path_style)
            .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
            .build();
        Ok(Self {
            bucket: config.bucket.clone(),
            link_base: link_base.into(),
            client: aws_sdk_s3::Client::from_conf(client_config),
        })
    }

    pub fn from_env() -> Result<Self, UploadsError> {
        let config = Config::from_env()?;
        let base = picture_link_base(|name| std::env::var(name).unwrap_or_default())?;
        Self::new(&config, format!("{base}{ARTICLE_IMAGE_ROUTE}"))
    }

    pub async fn get_object(&self, key: &str) -> Result<(Vec<u8>, String), ObjectError> {
        let failed =
            |error: String| ObjectError::Failed(anyhow::anyhow!("get object {key}: {error}"));
        let output = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .map_err(|error| {
                if error
                    .as_service_error()
                    .is_some_and(|service| service.is_no_such_key())
                {
                    ObjectError::NotFound
                } else {
                    failed(DisplayErrorContext(&error).to_string())
                }
            })?;
        let content_type = output.content_type().unwrap_or_default().to_string();
        let body = output
            .body
            .collect()
            .await
            .map_err(|error| failed(error.to_string()))?;
        Ok((body.into_bytes().to_vec(), content_type))
    }
}

#[async_trait]
impl ObjectStore for S3Store {
    async fn put_object(
        &self,
        key: &str,
        content_type: ContentType,
        body: Vec<u8>,
    ) -> anyhow::Result<()> {
        let length = i64::try_from(body.len())?;
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .body(ByteStream::from(body))
            .content_length(length)
            .content_type(content_type.as_str())
            .send()
            .await
            .map_err(|error| {
                anyhow::anyhow!("put object {key}: {}", DisplayErrorContext(&error))
            })?;
        Ok(())
    }

    fn public_url(&self, key: &str) -> String {
        let trimmed = key
            .strip_prefix(MIRROR_KEY_PREFIX)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(key);
        format!("{}/{trimmed}", self.link_base)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Bytes;
    use axum::http::{HeaderMap, Method, StatusCode, Uri};

    use super::*;

    type Seen = Arc<Mutex<Vec<(Method, String, String, Vec<u8>)>>>;

    fn config(endpoint: &str) -> Config {
        Config {
            endpoint: endpoint.to_string(),
            bucket: "realtalk-uploads".to_string(),
            region: "auto".to_string(),
            access_key_id: "k".to_string(),
            secret_access_key: "s".to_string(),
            force_path_style: true,
            public_url: String::new(),
        }
    }

    async fn fake_s3(seen: Seen) -> String {
        let router = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                let seen = seen.clone();
                async move {
                    if method == Method::GET {
                        let missing =
                            "<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code></Error>";
                        return (StatusCode::NOT_FOUND, missing);
                    }
                    let content_type = headers["content-type"].to_str().unwrap().to_string();
                    seen.lock().unwrap().push((
                        method,
                        uri.path().to_string(),
                        content_type,
                        body.to_vec(),
                    ));
                    (StatusCode::OK, "")
                }
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn put_sends_key_and_content_type_and_missing_keys_are_not_found() {
        let seen = Seen::default();
        let endpoint = fake_s3(seen.clone()).await;
        let store = S3Store::new(&config(&endpoint), "https://api.test").unwrap();
        let key = "articles/x/0123456789abcdef.jpg";
        store
            .put_object(key, ContentType::Jpeg, b"bytes".to_vec())
            .await
            .unwrap();
        let (method, path, content_type, body) = seen.lock().unwrap()[0].clone();
        assert_eq!(method, Method::PUT);
        assert_eq!(path, format!("/realtalk-uploads/{key}"));
        assert_eq!(content_type, "image/jpeg");
        assert_eq!(body, b"bytes");
        assert!(matches!(
            store.get_object(key).await,
            Err(ObjectError::NotFound)
        ));
    }

    #[test]
    fn public_url_is_the_api_picture_route() {
        let store = S3Store::new(
            &config("https://t3.example.test"),
            "https://api.test/api/v1/article-images",
        )
        .unwrap();
        assert_eq!(
            store.public_url("articles/x/0123456789abcdef.jpg"),
            "https://api.test/api/v1/article-images/x/0123456789abcdef.jpg"
        );
    }
}
