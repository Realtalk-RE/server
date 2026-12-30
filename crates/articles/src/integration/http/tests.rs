use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::TimeDelta;
use rt_core::accounts::{EmailDirectory, Identity, deterministic_id};
use serde_json::Value;
use tower::ServiceExt;

use super::*;
use crate::application::Editors;
use crate::domain::{ReviewConfig, Revision, SitemapStory};

#[derive(Default)]
struct Reader {
    articles: Vec<Article>,
    fail: bool,
}

#[async_trait]
impl ArticleReader for Reader {
    async fn list_published(&self, limit: i64) -> anyhow::Result<Vec<Article>> {
        assert_eq!(limit, 30);
        anyhow::ensure!(!self.fail, "boom");
        Ok(self.articles.clone())
    }

    async fn get_published(&self, id: Uuid) -> anyhow::Result<Option<Article>> {
        anyhow::ensure!(!self.fail, "boom");
        Ok(self.articles.iter().find(|item| item.id == id).cloned())
    }

    async fn list_for_sitemap(&self, limit: i64) -> anyhow::Result<Vec<SitemapStory>> {
        assert_eq!(limit, 10_000);
        anyhow::ensure!(!self.fail, "boom");
        Ok(self
            .articles
            .iter()
            .map(|item| SitemapStory {
                id: item.id,
                headline: item.headline.clone(),
                updated_at: item.published_at,
            })
            .collect())
    }
}

#[derive(Default)]
struct Reviewer {
    found: bool,
    set: Mutex<Option<Status>>,
    edited: Mutex<Option<ArticleEdit>>,
}

#[async_trait]
impl EditorialStore for Reviewer {
    async fn list_by_status(&self, _: Status, limit: i64) -> anyhow::Result<Vec<Article>> {
        assert_eq!(limit, 100);
        Ok(vec![Article::default()])
    }

    async fn get(&self, _: Uuid) -> anyhow::Result<Option<Article>> {
        Ok(None)
    }

    async fn update_content(
        &self,
        id: Uuid,
        edit: &ArticleEdit,
        author: &EditAuthor,
    ) -> anyhow::Result<Option<Article>> {
        assert_eq!(author.via, EditChannel::Site);
        if !self.found {
            return Ok(None);
        }
        *self.edited.lock().unwrap() = Some(edit.clone());
        Ok(Some(Article {
            id,
            topic: edit.topic.clone(),
            headline: edit.headline.clone(),
            dek: edit.dek.clone(),
            body: edit.body.clone(),
            status: Status::Published,
            published_at: Utc::now(),
            ..Article::default()
        }))
    }

    async fn set_status(&self, _: Uuid, status: Status) -> anyhow::Result<bool> {
        *self.set.lock().unwrap() = Some(status);
        Ok(self.found)
    }

    async fn list_revisions(&self, _: Uuid, _: i64) -> anyhow::Result<Vec<Revision>> {
        Ok(Vec::new())
    }

    async fn get_revision(&self, _: Uuid, _: Uuid) -> anyhow::Result<Option<Revision>> {
        Ok(None)
    }
}

struct Directory(HashMap<&'static str, &'static str>);

#[async_trait]
impl EmailDirectory for Directory {
    async fn verified_emails(&self, clerk_user_id: &str) -> anyhow::Result<Vec<String>> {
        Ok(self
            .0
            .get(clerk_user_id)
            .map(|email| vec![email.to_string()])
            .unwrap_or_default())
    }
}

#[derive(Default)]
struct Pictures {
    sizes: Mutex<Vec<usize>>,
    rejection: Option<&'static str>,
    failure: bool,
}

#[async_trait]
impl PictureStore for Pictures {
    async fn store_upload(&self, _: Uuid, body: Vec<u8>) -> Result<String, MirrorError> {
        self.sizes.lock().unwrap().push(body.len());
        if let Some(reason) = self.rejection {
            return Err(rt_uploads::PictureRejected {
                reason: reason.to_string(),
            }
            .into());
        }
        if self.failure {
            return Err(anyhow::anyhow!("bucket unavailable").into());
        }
        Ok("https://cdn.test/articles/x/stored.jpg".to_string())
    }
}

struct Objects;

#[async_trait]
impl ArticleImageReader for Objects {
    async fn get_object(&self, key: &str) -> Result<(Vec<u8>, String), ObjectError> {
        if key.contains("/aaaa") {
            return Ok((b"picture".to_vec(), "image/jpeg".to_string()));
        }
        if key.contains("/bbbb") {
            return Err(ObjectError::NotFound);
        }
        Err(ObjectError::Failed(anyhow::anyhow!("down")))
    }
}

fn editors() -> Arc<Editors> {
    let config = ReviewConfig {
        editor_emails: vec!["editor@example.test".to_string()],
        ..ReviewConfig::default()
    };
    let directory = Directory(HashMap::from([
        ("user_editor", "editor@example.test"),
        ("user_reader", "reader@example.test"),
    ]));
    Arc::new(Editors::new(&config, Some(Arc::new(directory))))
}

fn reviewing(reviewer: Arc<Reviewer>, pictures: Option<Arc<Pictures>>) -> Router {
    let mut handler = HttpHandler::new(Arc::new(Reader::default()));
    handler.enable_review(reviewer, editors());
    if let Some(pictures) = pictures {
        handler.enable_pictures(pictures);
    }
    routes(Arc::new(handler))
}

async fn send(
    router: Router,
    method: &str,
    path: &str,
    user: Option<&str>,
    content_type: &str,
    body: Vec<u8>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", content_type)
        .body(Body::from(body))
        .unwrap();
    if let Some(user) = user {
        request.extensions_mut().insert(Identity {
            user_id: deterministic_id(user).unwrap(),
            clerk_user_id: user.to_string(),
        });
    }
    let response = router.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, headers, body.to_vec())
}

fn parsed(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap()
}

#[tokio::test]
async fn the_sitemap_lists_slugs_and_update_times() {
    let id = Uuid::new_v4();
    let article = Article {
        id,
        headline: "Rents rise".to_string(),
        published_at: "2026-03-04T05:06:07Z".parse().unwrap(),
        ..Article::default()
    };
    for (fail, expected) in [
        (false, StatusCode::OK),
        (true, StatusCode::INTERNAL_SERVER_ERROR),
    ] {
        let router = public_routes(Arc::new(HttpHandler::new(Arc::new(Reader {
            articles: vec![article.clone()],
            fail,
        }))));
        let path = "/api/v1/sitemap/articles";
        let (status, _, body) = send(router, "GET", path, None, "", Vec::new()).await;
        assert_eq!(status, expected);
        if !fail {
            assert_eq!(
                parsed(&body),
                json!({"articles": [{
                    "slug": format!("rents-rise-{id}"),
                    "updated_at": "2026-03-04T05:06:07Z"
                }]})
            );
        }
    }
}

#[tokio::test]
async fn the_feed_has_the_expected_shape() {
    let id = Uuid::new_v4();
    let article = Article {
        id,
        source_url: "https://example.test/source".to_string(),
        source_outlet: "Example Outlet".to_string(),
        topic: "Policy".to_string(),
        headline: "Headline".to_string(),
        dek: "Dek.".to_string(),
        sentiment: "down".to_string(),
        sentiment_label: "New restriction".to_string(),
        status: Status::Published,
        published_at: Utc::now() - TimeDelta::hours(2),
        body: Vec::new(),
    };
    let date = article.published_at.format("%b %-d, %Y").to_string();
    let router = public_routes(Arc::new(HttpHandler::new(Arc::new(Reader {
        articles: vec![article],
        fail: false,
    }))));
    let (status, headers, body) = send(
        router.clone(),
        "GET",
        "/api/v1/articles",
        None,
        "",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "application/json");
    let text = String::from_utf8(body).unwrap();
    let expected = format!(
        "{{\"articles\":[{{\"id\":\"{id}\",\"slug\":\"headline-{id}\",\"topic_label\":\"Policy\",\"headline\":\"Headline\",\"dek\":\"Dek.\",\"sentiment\":\"down\",\"sentiment_label\":\"New restriction\",\"author\":\"RealTalk Staff\",\"outlet\":\"Example Outlet\",\"time\":\"2h\",\"sources_href\":\"https://example.test/source\",\"date\":\"{date}\",\"body\":[],\"read_minutes\":1}}]}}\n"
    );
    assert_eq!(text, expected);

    let path = format!("/api/v1/articles/anything-{id}");
    let (status, _, body) = send(router.clone(), "GET", &path, None, "", Vec::new()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parsed(&body)["article"]["id"], id.to_string());
    for path in [
        "/api/v1/articles/nope".to_string(),
        format!("/api/v1/articles/{}", Uuid::new_v4()),
    ] {
        let (status, _, body) = send(router.clone(), "GET", &path, None, "", Vec::new()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(parsed(&body)["error"], "article not found");
    }
}

#[tokio::test]
async fn store_errors_are_500() {
    let router = public_routes(Arc::new(HttpHandler::new(Arc::new(Reader {
        articles: Vec::new(),
        fail: true,
    }))));
    let (status, _, body) = send(
        router.clone(),
        "GET",
        "/api/v1/articles",
        None,
        "",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(parsed(&body)["error"], "could not load articles");
    let path = format!("/api/v1/articles/{}", Uuid::new_v4());
    let (status, _, body) = send(router, "GET", &path, None, "", Vec::new()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(parsed(&body)["error"], "could not load article");
}

#[tokio::test]
async fn review_routes() {
    let id = Uuid::new_v4();
    let one = format!("/api/v1/review/articles/{id}");
    let list = "/api/v1/review/articles".to_string();
    let bad_list = "/api/v1/review/articles?status=draft".to_string();
    let publish = r#"{"status":"published"}"#;
    let cases = [
        ("user_editor", "GET", &list, "", true, 200, None),
        ("user_reader", "GET", &list, "", true, 403, None),
        ("user_editor", "GET", &bad_list, "", true, 400, None),
        (
            "user_editor",
            "PATCH",
            &one,
            publish,
            true,
            200,
            Some(Status::Published),
        ),
        (
            "user_editor",
            "PATCH",
            &one,
            r#"{"status":"rejected"}"#,
            true,
            200,
            Some(Status::Rejected),
        ),
        (
            "user_editor",
            "PATCH",
            &one,
            r#"{"status":"live"}"#,
            true,
            400,
            None,
        ),
        (
            "user_editor",
            "PATCH",
            &one,
            r#"{"status":"published","x":1}"#,
            true,
            400,
            None,
        ),
        (
            "user_editor",
            "PATCH",
            &one,
            r#"{"status":"published"}{}"#,
            true,
            400,
            None,
        ),
        (
            "user_editor",
            "PATCH",
            &one,
            publish,
            false,
            404,
            Some(Status::Published),
        ),
        ("user_reader", "PATCH", &one, publish, true, 403, None),
    ];
    for (user, method, path, body, found, expected, set) in cases {
        let reviewer = Arc::new(Reviewer {
            found,
            ..Reviewer::default()
        });
        let router = reviewing(reviewer.clone(), None);
        let (status, _, _) = send(
            router,
            method,
            path,
            Some(user),
            "application/json",
            body.into(),
        )
        .await;
        assert_eq!(status.as_u16(), expected, "{method} {path} {body}");
        assert_eq!(*reviewer.set.lock().unwrap(), set, "{body}");
    }
}

#[tokio::test]
async fn editor_answers_without_403() {
    for (user, expected) in [
        (Some("user_editor"), true),
        (Some("user_reader"), false),
        (None, false),
    ] {
        let router = reviewing(Arc::new(Reviewer::default()), None);
        let (status, _, body) =
            send(router, "GET", "/api/v1/review/me", user, "", Vec::new()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(parsed(&body)["editor"], expected);
    }
}

#[tokio::test]
async fn edit_route() {
    let id = Uuid::new_v4();
    let path = format!("/api/v1/review/articles/{id}/content");
    let plain = r#"{"topic":"Rates","headline":"H","dek":"D","body":[]}"#.to_string();
    let long = format!(
        r#"{{"topic":"Rates","headline":"H","dek":"D","body":[{}{{"text":"x"}}]}}"#,
        format!(r#"{{"text":"{}"}},"#, "x".repeat(4000)).repeat(5)
    );
    let save = r#"{"topic":"Rates","headline":"  New   headline ","dek":"Dek.","body":[{"layout":"stack","parts":[{"heading":"Why"},{"text":"Because."},{"text":"  "}]}]}"#.to_string();
    let cases = [
        ("user_editor", save, true, 200),
        ("user_reader", plain.clone(), true, 403),
        ("user_editor", plain.replace("\"H\"", "\" \""), true, 400),
        ("user_editor", plain.replace("\"D\"", "\"\""), true, 400),
        ("user_editor", plain.replace("Rates", "Gossip"), true, 400),
        (
            "user_editor",
            plain.replace("[]", r#"[{"heading":"a","text":"b"}]"#),
            true,
            400,
        ),
        ("user_editor", long, true, 400),
        (
            "user_editor",
            plain.replace("[]", r#"[],"status":"published""#),
            true,
            400,
        ),
        (
            "user_editor",
            plain.replace("[]", r#"[{"parts":[{"extra":1}]}]"#),
            true,
            400,
        ),
        ("user_editor", "[]".to_string(), true, 400),
        ("user_editor", plain, false, 404),
    ];
    for (user, body, found, expected) in cases {
        let reviewer = Arc::new(Reviewer {
            found,
            ..Reviewer::default()
        });
        let router = reviewing(reviewer.clone(), None);
        let (status, _, out) = send(
            router,
            "PUT",
            &path,
            Some(user),
            "application/json",
            body.clone().into(),
        )
        .await;
        assert_eq!(status.as_u16(), expected, "{body}");
        if expected != 200 {
            continue;
        }
        let edited = reviewer.edited.lock().unwrap().clone().unwrap();
        assert_eq!(edited.headline, "New headline");
        assert_eq!(
            edited.body[0].parts,
            vec![Block::heading("Why"), Block::text("Because.")]
        );
        let article = &parsed(&out)["article"];
        assert_eq!(article["slug"], format!("new-headline-{id}"));
        assert_eq!(article["status"], "published");
    }
}

fn multipart_body(field: &str, content: &[u8]) -> (String, Vec<u8>) {
    let mut body = format!(
        "--XX\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"photo.jpg\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(content);
    body.extend_from_slice(b"\r\n--XX--\r\n");
    ("multipart/form-data; boundary=XX".to_string(), body)
}

async fn upload(
    pictures: Option<Arc<Pictures>>,
    user: &str,
    content_type: &str,
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let router = reviewing(Arc::new(Reviewer::default()), pictures);
    let path = "/api/v1/review/articles/images";
    let (status, _, body) = send(router, "POST", path, Some(user), content_type, body).await;
    (status, parsed(&body))
}

#[tokio::test]
async fn picture_upload_returns_the_public_url() {
    let pictures = Arc::new(Pictures::default());
    let (content_type, body) = multipart_body("image", b"\xff\xd8\xff\xe0 jpeg bytes");
    let (status, out) = upload(Some(pictures.clone()), "user_editor", &content_type, body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(out["url"], "https://cdn.test/articles/x/stored.jpg");
    assert_eq!(pictures.sizes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn picture_upload_failures() {
    let (content_type, body) = multipart_body("image", b"\xff\xd8\xff\xe0 bytes");
    let working = || Some(Arc::new(Pictures::default()));
    let (status, out) = upload(working(), "user_reader", &content_type, body.clone()).await;
    assert_eq!(
        (status.as_u16(), &out["error"]),
        (403, &json!("not an editor"))
    );
    let (status, _) = upload(None, "user_editor", &content_type, body.clone()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (other_type, other_body) = multipart_body("file", b"bytes");
    let (status, out) = upload(working(), "user_editor", &other_type, other_body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(out["error"], "add the picture as the \"image\" field");
    let (status, out) = upload(working(), "user_editor", &content_type, Vec::new()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(out["error"], "add the picture as the \"image\" field");
    let (status, _) = upload(working(), "user_editor", "application/json", b"{}".to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let rejecting = Arc::new(Pictures {
        rejection: Some("not a picture"),
        ..Pictures::default()
    });
    let (status, out) = upload(Some(rejecting), "user_editor", &content_type, body.clone()).await;
    assert_eq!(
        (status.as_u16(), &out["error"]),
        (400, &json!("not a picture"))
    );
    let failing = Arc::new(Pictures {
        failure: true,
        ..Pictures::default()
    });
    let (status, _) = upload(Some(failing), "user_editor", &content_type, body).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn oversized_pictures_never_reach_the_store() {
    for size in [
        MAX_MIRRORED_IMAGE_BYTES + 1,
        MAX_MIRRORED_IMAGE_BYTES + (2 << 20),
    ] {
        let pictures = Arc::new(Pictures::default());
        let (content_type, body) = multipart_body("image", &vec![0; size]);
        let (status, out) =
            upload(Some(pictures.clone()), "user_editor", &content_type, body).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(out["error"], "the picture is larger than 10 MB");
        assert!(pictures.sizes.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn article_pictures_are_served_immutably() {
    let mut handler = HttpHandler::new(Arc::new(Reader::default()));
    handler.enable_article_images(Arc::new(Objects));
    let router = public_routes(Arc::new(handler));
    let folder = Uuid::new_v4();
    let base = format!("/api/v1/article-images/{folder}");
    let found = format!("{base}/aaaaaaaaaaaaaaaa.jpg");
    let (status, headers, body) = send(router.clone(), "GET", &found, None, "", Vec::new()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "image/jpeg");
    assert_eq!(headers["cache-control"], PICTURE_CACHE_CONTROL);
    assert_eq!(body, b"picture");
    for path in [
        format!("{base}/bbbbbbbbbbbbbbbb.png"),
        format!("{base}/nothex.png"),
        "/api/v1/article-images/".to_string(),
        "/api/v1/article-images/../secret".to_string(),
    ] {
        let (status, _, body) = send(router.clone(), "GET", &path, None, "", Vec::new()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(body, b"404 page not found\n", "{path}");
    }
    let broken = format!("{base}/cccccccccccccccc.webp");
    let (status, _, _) = send(router, "GET", &broken, None, "", Vec::new()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}
