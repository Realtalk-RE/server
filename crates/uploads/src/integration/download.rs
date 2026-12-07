use std::time::Duration;

use async_trait::async_trait;
use reqwest::{StatusCode, header, redirect};

use crate::application::PictureDownloader;
use crate::domain::{
    ContentType, MAX_MIRRORED_IMAGE_BYTES, PictureRejected, declared_image_type, sniff_image,
};

const MIRROR_FETCH_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_MIRROR_REDIRECTS: usize = 3;
const USER_AGENT: &str = "Go-http-client/1.1";

pub struct HttpPictureDownloader {
    client: reqwest::Client,
}

fn mirror_redirect_policy() -> redirect::Policy {
    redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_MIRROR_REDIRECTS {
            attempt.error("the picture link redirects too many times")
        } else if attempt.url().scheme() != "https" {
            attempt.error("the picture link redirects to a non-https address")
        } else {
            attempt.follow()
        }
    })
}

impl HttpPictureDownloader {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(MIRROR_FETCH_TIMEOUT)
                .redirect(mirror_redirect_policy())
                .user_agent(USER_AGENT)
                .referer(true)
                .build()?,
        })
    }
}

#[async_trait]
impl PictureDownloader for HttpPictureDownloader {
    async fn download(&self, link: &str) -> Result<(Vec<u8>, ContentType), PictureRejected> {
        let url = reqwest::Url::parse(link)
            .map_err(|_| PictureRejected::new("the picture link is not valid"))?;
        let mut response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|_| PictureRejected::new("the picture could not be downloaded"))?;
        if response.status() != StatusCode::OK {
            return Err(PictureRejected::new(format!(
                "the picture link returned status {}",
                response.status().as_u16()
            )));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_MIRRORED_IMAGE_BYTES as u64)
        {
            return Err(PictureRejected::too_large());
        }
        let declared = declared_image_type(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default(),
        )?;
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| PictureRejected::new("the picture could not be read"))?
        {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_MIRRORED_IMAGE_BYTES {
                return Err(PictureRejected::too_large());
            }
        }
        let sniffed = sniff_image(&body)?;
        if sniffed != declared {
            return Err(PictureRejected::new(format!(
                "the file is {:?} but its content is {:?}",
                declared.as_str(),
                sniffed.as_str()
            )));
        }
        Ok((body, declared))
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::response::Response;
    use axum::routing::get;

    use super::*;

    const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0\x00\x10JFIF";

    async fn serve(status: u16, content_type: &'static str, body: Vec<u8>) -> String {
        let router = Router::new().route(
            "/photo",
            get(move || async move {
                Response::builder()
                    .status(status)
                    .header("content-type", content_type)
                    .header("location", "http://127.0.0.1:9/photo.jpg")
                    .body(Body::from(body))
                    .unwrap()
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await });
        format!("http://{address}/photo")
    }

    async fn download(link: &str) -> Result<(Vec<u8>, ContentType), PictureRejected> {
        HttpPictureDownloader::new().unwrap().download(link).await
    }

    fn jpeg_of(length: usize) -> Vec<u8> {
        let mut body = JPEG.to_vec();
        body.resize(length, 0);
        body
    }

    #[tokio::test]
    async fn each_allowed_type_is_accepted() {
        let cases: [(&str, &[u8], ContentType); 3] = [
            ("image/jpeg", JPEG, ContentType::Jpeg),
            ("image/png", b"\x89PNG\r\n\x1a\n", ContentType::Png),
            (
                "image/webp",
                b"RIFF\x24\x00\x00\x00WEBPVP8 ",
                ContentType::WebP,
            ),
        ];
        for (header, body, expected) in cases {
            let link = serve(200, header, body.to_vec()).await;
            assert_eq!(download(&link).await.unwrap(), (body.to_vec(), expected));
        }
    }

    #[tokio::test]
    async fn the_size_cap_is_inclusive() {
        let link = serve(200, "image/jpeg", jpeg_of(MAX_MIRRORED_IMAGE_BYTES)).await;
        assert!(download(&link).await.is_ok());
        let link = serve(200, "image/jpeg", jpeg_of(MAX_MIRRORED_IMAGE_BYTES + 1)).await;
        assert!(download(&link).await.unwrap_err().reason.contains("10 MB"));
    }

    #[tokio::test]
    async fn wrong_content_types_are_refused() {
        let cases: [(&str, &[u8]); 5] = [
            (
                "text/html; charset=utf-8",
                b"<html>not a picture</html>".as_slice(),
            ),
            ("image/gif", JPEG),
            ("image/svg+xml", b"<svg></svg>"),
            ("image/png", JPEG),
            ("image/jpeg", b"<html></html>"),
        ];
        for (header, body) in cases {
            let link = serve(200, header, body.to_vec()).await;
            assert!(download(&link).await.is_err(), "{header}");
        }
    }

    #[tokio::test]
    async fn bad_statuses_and_insecure_redirects_are_refused() {
        let link = serve(404, "image/jpeg", JPEG.to_vec()).await;
        assert_eq!(
            download(&link).await.unwrap_err().reason,
            "the picture link returned status 404"
        );
        let link = serve(302, "image/jpeg", Vec::new()).await;
        assert_eq!(
            download(&link).await.unwrap_err().reason,
            "the picture could not be downloaded"
        );
    }
}
