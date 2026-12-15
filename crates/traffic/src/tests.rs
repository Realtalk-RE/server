use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use chrono::{DateTime, TimeZone, Utc};
use rt_core::accounts::{Identity, Viewer};
use tower::ServiceExt;
use uuid::Uuid;

use crate::domain::{site_path, visitor_id};
use crate::*;

#[derive(Default)]
struct MemoryStore(Mutex<Vec<(String, String, DateTime<Utc>)>>);

#[async_trait]
impl Store for MemoryStore {
    async fn record(&self, path: &str, visitor: &str, at: DateTime<Utc>) -> Result<(), Error> {
        self.0
            .lock()
            .unwrap()
            .push((path.into(), visitor.into(), at));
        Ok(())
    }

    async fn summary(&self, since: DateTime<Utc>) -> Result<Vec<PageStats>, Error> {
        let rows = self.0.lock().unwrap();
        let mut paths: Vec<String> = rows.iter().map(|row| row.0.clone()).collect();
        paths.sort();
        paths.dedup();
        Ok(paths
            .into_iter()
            .map(|path| {
                let hits: Vec<_> = rows
                    .iter()
                    .filter(|row| row.0 == path && row.2 >= since)
                    .collect();
                let mut visitors: Vec<_> = hits.iter().map(|row| row.1.clone()).collect();
                visitors.sort();
                visitors.dedup();
                PageStats {
                    path,
                    views: hits.len() as i64,
                    visitors: visitors.len() as i64,
                }
            })
            .filter(|stats| stats.views > 0)
            .collect())
    }
}

struct Everyone(bool);

#[async_trait]
impl Admins for Everyone {
    async fn allowed(&self, _viewer: &Viewer) -> bool {
        self.0
    }
}

fn service(admin: bool) -> TrafficService {
    TrafficService::new(Arc::new(MemoryStore::default()), Arc::new(Everyone(admin)))
}

fn member() -> Viewer {
    Viewer(Some(Identity {
        user_id: Uuid::new_v4(),
        clerk_user_id: "clerk".into(),
    }))
}

#[test]
fn site_pages_keep_their_path_and_drop_the_query() {
    assert_eq!(
        site_path("/markets/phx?tab=rent#top").as_deref(),
        Some("/markets/phx")
    );
    assert_eq!(site_path("/").as_deref(), Some("/"));
    assert_eq!(
        site_path("/Learn/Construction/").as_deref(),
        Some("/learn/construction")
    );
}

#[test]
fn user_generated_pages_are_never_recorded() {
    for path in [
        "/forums/a",
        "/people/ravi",
        "/profile",
        "/me",
        "/saved",
        "/share/x",
        "/admin",
    ] {
        assert_eq!(site_path(path), None, "{path}");
    }
}

#[test]
fn news_discussion_counts_toward_the_story() {
    assert_eq!(
        site_path("/news/a-story/discussion").as_deref(),
        Some("/news/a-story")
    );
}

#[test]
fn odd_paths_are_ignored() {
    assert_eq!(site_path("/markets/<script>"), None);
    assert_eq!(site_path("/a/b/c/d"), None);
    assert_eq!(site_path(&format!("/news/{}", "x".repeat(200))), None);
}

#[test]
fn signed_in_visitors_use_their_account_and_others_need_a_key() {
    let id = Uuid::new_v4();
    assert_eq!(visitor_id(Some(id), "").unwrap(), format!("u:{id}"));
    assert_eq!(visitor_id(None, "abcd-1234").unwrap(), "a:abcd-1234");
    assert!(visitor_id(None, "short").is_err());
    assert!(visitor_id(None, "bad key here!").is_err());
}

#[tokio::test]
async fn views_and_unique_visitors_are_counted_per_page() {
    let service = service(true);
    let ravi = member();
    service.record(&ravi, "/prices", "").await.unwrap();
    service.record(&ravi, "/prices", "").await.unwrap();
    service
        .record(&Viewer(None), "/prices", "anon-key-1")
        .await
        .unwrap();
    let pages = service.summary(&ravi).await.unwrap();
    assert_eq!(
        pages,
        vec![PageStats {
            path: "/prices".into(),
            views: 3,
            visitors: 2
        }]
    );
}

#[tokio::test]
async fn visits_older_than_the_window_are_left_out() {
    let service = service(true);
    service
        .record(&Viewer(None), "/prices", "anon-key-1")
        .await
        .unwrap();
    let mut later = service;
    later.now = Arc::new(|| Utc.with_ymd_and_hms(2999, 1, 1, 0, 0, 0).unwrap());
    assert!(later.summary(&member()).await.unwrap().is_empty());
}

#[tokio::test]
async fn only_editors_see_the_summary() {
    let result = service(false).summary(&member()).await;
    assert!(matches!(result, Err(Error::Forbidden)));
}

fn app(service: TrafficService) -> Router {
    routes(Arc::new(HttpHandler::new(Arc::new(service))))
}

async fn post(app: Router, body: &str) -> StatusCode {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/traffic/visit")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    app.oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn http_visit_accepts_a_page_and_rejects_a_bad_key() {
    assert_eq!(
        post(
            app(service(true)),
            r#"{"path":"/prices","visitor":"anon-key-1"}"#
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        post(app(service(true)), r#"{"path":"/prices","visitor":"x"}"#).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post(app(service(true)), "not json").await,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn http_summary_refuses_anyone_who_is_not_an_editor() {
    let request = Request::builder()
        .uri("/api/v1/traffic/summary")
        .body(Body::empty())
        .unwrap();
    let response = app(service(false)).oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}
