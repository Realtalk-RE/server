use std::sync::Arc;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use uuid::{Uuid, uuid};

use crate::domain::{
    ContentType, MAX_MIRRORED_IMAGE_BYTES, MIRROR_KEY_PREFIX, MirrorError, PictureRejected,
    compress_listing_photo, is_https_link, sniff_image,
};

const MIRROR_HASH_LENGTH: usize = 16;
const LISTING_PHOTO_FOLDER: Uuid = uuid!("00000000-0000-4000-8000-0000000000a1");

#[async_trait]
pub trait ObjectStore: Send + Sync {
    async fn put_object(
        &self,
        key: &str,
        content_type: ContentType,
        body: Vec<u8>,
    ) -> anyhow::Result<()>;

    fn public_url(&self, key: &str) -> String;
}

#[async_trait]
pub trait PictureDownloader: Send + Sync {
    async fn download(&self, link: &str) -> Result<(Vec<u8>, ContentType), PictureRejected>;
}

#[derive(Clone)]
pub struct ImageMirror {
    objects: Arc<dyn ObjectStore>,
    downloader: Arc<dyn PictureDownloader>,
}

impl ImageMirror {
    pub fn new(objects: Arc<dyn ObjectStore>, downloader: Arc<dyn PictureDownloader>) -> Self {
        Self {
            objects,
            downloader,
        }
    }

    pub async fn mirror(&self, article_id: Uuid, source_url: &str) -> Result<String, MirrorError> {
        let link = source_url.trim();
        if link.starts_with(&self.public_base()) {
            return Ok(link.to_string());
        }
        if !is_https_link(link) {
            return Err(PictureRejected::new("the picture link must be https").into());
        }
        let (body, content_type) = self.downloader.download(link).await?;
        self.store(article_id, body, content_type).await
    }

    pub async fn store_upload(
        &self,
        article_id: Uuid,
        body: Vec<u8>,
    ) -> Result<String, MirrorError> {
        if body.len() > MAX_MIRRORED_IMAGE_BYTES {
            return Err(PictureRejected::too_large().into());
        }
        let content_type = sniff_image(&body)?;
        self.store(article_id, body, content_type).await
    }

    pub async fn mirror_listing_photo(&self, source_url: &str) -> Result<String, MirrorError> {
        let (body, _) = self.downloader.download(source_url).await?;
        let compressed = tokio::task::spawn_blocking(move || compress_listing_photo(&body))
            .await
            .map_err(|error| anyhow::anyhow!("encode listing photo: {error}"))??;
        self.store(LISTING_PHOTO_FOLDER, compressed, ContentType::Jpeg)
            .await
    }

    pub async fn store_listing_photo(&self, body: Vec<u8>) -> Result<String, MirrorError> {
        if body.len() > MAX_MIRRORED_IMAGE_BYTES {
            return Err(PictureRejected::too_large().into());
        }
        sniff_image(&body)?;
        let compressed = tokio::task::spawn_blocking(move || compress_listing_photo(&body))
            .await
            .map_err(|error| anyhow::anyhow!("encode listing photo: {error}"))??;
        self.store(LISTING_PHOTO_FOLDER, compressed, ContentType::Jpeg)
            .await
    }

    pub fn public_base(&self) -> String {
        self.objects.public_url("")
    }

    pub fn public_host(&self) -> String {
        url::Url::parse(&self.public_base())
            .ok()
            .and_then(|parsed| {
                parsed.host_str().map(|host| {
                    host.trim_start_matches('[')
                        .trim_end_matches(']')
                        .to_string()
                })
            })
            .unwrap_or_default()
    }

    async fn store(
        &self,
        article_id: Uuid,
        body: Vec<u8>,
        content_type: ContentType,
    ) -> Result<String, MirrorError> {
        if !is_https_link(&self.public_base()) {
            return Err(anyhow::anyhow!(
                "the article picture link base must be https; set SITE_URL"
            )
            .into());
        }
        let digest = hex::encode(Sha256::digest(&body));
        let key = format!(
            "{MIRROR_KEY_PREFIX}/{article_id}/{}.{}",
            &digest[..MIRROR_HASH_LENGTH],
            content_type.extension()
        );
        self.objects
            .put_object(&key, content_type, body)
            .await
            .map_err(|error| anyhow::anyhow!("store picture: {error:#}"))?;
        Ok(self.objects.public_url(&key))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct FakeObjects {
        base: &'static str,
        puts: Mutex<Vec<(String, ContentType, Vec<u8>)>>,
    }

    impl FakeObjects {
        fn new(base: &'static str) -> Arc<Self> {
            Arc::new(Self {
                base,
                puts: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait]
    impl ObjectStore for FakeObjects {
        async fn put_object(
            &self,
            key: &str,
            content_type: ContentType,
            body: Vec<u8>,
        ) -> anyhow::Result<()> {
            self.puts
                .lock()
                .unwrap()
                .push((key.to_string(), content_type, body));
            Ok(())
        }

        fn public_url(&self, key: &str) -> String {
            format!("{}/{key}", self.base)
        }
    }

    struct FakeDownloader(Option<(Vec<u8>, ContentType)>);

    #[async_trait]
    impl PictureDownloader for FakeDownloader {
        async fn download(&self, _: &str) -> Result<(Vec<u8>, ContentType), PictureRejected> {
            Ok(self.0.clone().expect("unexpected download"))
        }
    }

    const WEBP: &[u8] = b"RIFF\x24\x00\x00\x00WEBPVP8 \x00\x00";

    fn rejected(result: Result<String, MirrorError>) -> String {
        match result {
            Err(MirrorError::Rejected(rejected)) => rejected.reason,
            other => panic!("expected a rejection, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn pictures_are_stored_under_the_article_key() {
        let objects = FakeObjects::new("https://cdn.test/bucket");
        let downloader = FakeDownloader(Some((b"\xFF\xD8\xFF".to_vec(), ContentType::Jpeg)));
        let mirror = ImageMirror::new(objects.clone(), Arc::new(downloader));
        let id = Uuid::new_v4();
        let link = mirror.mirror(id, "https://news.test/a").await.unwrap();
        let puts = objects.puts.lock().unwrap();
        let (key, content_type, _) = &puts[0];
        assert!(key.starts_with(&format!("articles/{id}/")), "{key}");
        assert!(key.ends_with(".jpg"));
        assert_eq!(key.len(), "articles//".len() + 36 + 16 + ".jpg".len());
        assert_eq!(*content_type, ContentType::Jpeg);
        assert_eq!(link, objects.public_url(key));
    }

    #[tokio::test]
    async fn bucket_and_insecure_links_are_not_fetched() {
        let objects = FakeObjects::new("https://cdn.test/bucket");
        let mirror = ImageMirror::new(objects.clone(), Arc::new(FakeDownloader(None)));
        let link = "https://cdn.test/bucket/articles/x/abc.jpg";
        assert_eq!(mirror.mirror(Uuid::new_v4(), link).await.unwrap(), link);
        rejected(
            mirror
                .mirror(Uuid::new_v4(), "http://news.test/a.jpg")
                .await,
        );
        assert!(objects.puts.lock().unwrap().is_empty());
        assert_eq!(mirror.public_host(), "cdn.test");
    }

    #[tokio::test]
    async fn an_insecure_link_base_stores_nothing() {
        let objects = FakeObjects::new("http://cdn.test/bucket");
        let mirror = ImageMirror::new(objects.clone(), Arc::new(FakeDownloader(None)));
        let result = mirror.store_upload(Uuid::new_v4(), WEBP.to_vec()).await;
        assert!(matches!(result, Err(MirrorError::Failed(_))));
        assert!(objects.puts.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn uploads_are_sniffed_and_size_capped() {
        let objects = FakeObjects::new("https://cdn.test/bucket");
        let mirror = ImageMirror::new(objects.clone(), Arc::new(FakeDownloader(None)));
        let pdf = b"%PDF-1.7 not a picture".to_vec();
        rejected(mirror.store_upload(Uuid::new_v4(), pdf).await);
        let mut oversized = WEBP.to_vec();
        oversized.resize(MAX_MIRRORED_IMAGE_BYTES + 1, 0);
        rejected(mirror.store_upload(Uuid::new_v4(), oversized).await);
        mirror
            .store_upload(Uuid::new_v4(), WEBP.to_vec())
            .await
            .unwrap();
        let puts = objects.puts.lock().unwrap();
        assert_eq!(puts.len(), 1);
        assert_eq!(puts[0].1, ContentType::WebP);
    }
}
