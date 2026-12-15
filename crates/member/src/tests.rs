use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use rt_core::accounts::Identity;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::*;

#[derive(Default)]
struct MemoryStore(Mutex<HashMap<Uuid, Answers>>);

#[async_trait]
impl Store for MemoryStore {
    async fn read(&self, actor: Uuid) -> Result<Answers, Error> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(&actor)
            .cloned()
            .unwrap_or_default())
    }

    async fn write(&self, actor: Uuid, answers: &Answers) -> Result<(), Error> {
        self.0.lock().unwrap().insert(actor, answers.clone());
        Ok(())
    }
}

fn service() -> MemberService {
    MemberService::new(Arc::new(MemoryStore::default()))
}

fn answers() -> Answers {
    Answers {
        role: "investor".into(),
        strategies: vec!["brrrr".into(), "flip".into()],
        market_ids: vec!["phoenix-az".into(), "austin-tx".into()],
    }
}

#[tokio::test]
async fn a_new_member_has_empty_answers() {
    assert_eq!(
        service().answers(Uuid::new_v4()).await.unwrap(),
        Answers::default()
    );
}

#[tokio::test]
async fn saved_answers_come_back() {
    let service = service();
    let ravi = Uuid::new_v4();
    service.save(ravi, answers()).await.unwrap();
    assert_eq!(service.answers(ravi).await.unwrap(), answers());
}

#[tokio::test]
async fn each_member_has_their_own_answers() {
    let service = service();
    service.save(Uuid::new_v4(), answers()).await.unwrap();
    assert_eq!(
        service.answers(Uuid::new_v4()).await.unwrap(),
        Answers::default()
    );
}

#[tokio::test]
async fn saving_again_replaces_the_answers() {
    let service = service();
    let ravi = Uuid::new_v4();
    service.save(ravi, answers()).await.unwrap();
    let saved = service.save(ravi, Answers::default()).await.unwrap();
    assert_eq!(saved, Answers::default());
    assert_eq!(service.answers(ravi).await.unwrap(), Answers::default());
}

#[tokio::test]
async fn duplicates_are_dropped_and_space_is_trimmed() {
    let messy = Answers {
        role: " agent ".into(),
        strategies: vec!["flip".into(), " flip ".into()],
        market_ids: vec!["austin-tx".into(), "austin-tx".into()],
    };
    let saved = service().save(Uuid::new_v4(), messy).await.unwrap();
    assert_eq!(saved.role, "agent");
    assert_eq!(saved.strategies, vec!["flip"]);
    assert_eq!(saved.market_ids, vec!["austin-tx"]);
}

type Spoil = (&'static str, fn(&mut Answers));

#[tokio::test]
async fn save_rejects_bad_input() {
    let cases: [Spoil; 6] = [
        ("unknown role", |a| a.role = "wizard".into()),
        ("unknown strategy", |a| {
            a.strategies = vec!["day-trade".into()]
        }),
        ("six cities", |a| {
            a.market_ids = (0..6).map(|n| format!("city-{n}")).collect();
        }),
        ("upper case city", |a| a.market_ids = vec!["Austin".into()]),
        ("one letter city", |a| a.market_ids = vec!["a".into()]),
        ("long city", |a| a.market_ids = vec!["a".repeat(81)]),
    ];
    for (name, spoil) in cases {
        let mut candidate = answers();
        spoil(&mut candidate);
        assert!(
            service().save(Uuid::new_v4(), candidate).await.is_err(),
            "{name}"
        );
    }
}

fn app() -> Router {
    routes(Arc::new(HttpHandler::new(Arc::new(service()))))
}

async fn send(
    app: &Router,
    method: Method,
    actor: Option<Uuid>,
    body: &str,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri("/api/v1/me/member")
        .body(Body::from(body.to_string()))
        .unwrap();
    if let Some(user_id) = actor {
        request.extensions_mut().insert(Identity {
            user_id,
            clerk_user_id: "clerk".into(),
        });
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn http_needs_a_session() {
    let app = app();
    for method in [Method::GET, Method::PUT] {
        let (status, _) = send(&app, method, None, "{}").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn http_save_and_read_round_trip() {
    let app = app();
    let ravi = Some(Uuid::new_v4());
    let body = r#"{"role":"investor","strategies":["brrrr"],"market_ids":["austin-tx"]}"#;
    let (status, saved) = send(&app, Method::PUT, ravi, body).await;
    assert_eq!(status, StatusCode::OK);
    let expected = json!({"role":"investor","strategies":["brrrr"],"market_ids":["austin-tx"]});
    assert_eq!(saved, expected);
    let (_, read) = send(&app, Method::GET, ravi, "").await;
    assert_eq!(read, expected);
}

#[tokio::test]
async fn http_empty_member_reads_empty_lists() {
    let (status, read) = send(&app(), Method::GET, Some(Uuid::new_v4()), "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read, json!({"role":"","strategies":[],"market_ids":[]}));
}

#[tokio::test]
async fn http_rejects_bad_saves() {
    let app = app();
    let ravi = Some(Uuid::new_v4());
    let oversized = format!(r#"{{"role":"{}"}}"#, "a".repeat(9000));
    for body in [
        r#"{"role":"wizard"}"#,
        r#"{"strategies":["day-trade"]}"#,
        r#"{"role":"agent","owner":"me"}"#,
        r#"[]"#,
        r#"{} {}"#,
        oversized.as_str(),
    ] {
        let (status, _) = send(&app, Method::PUT, ravi, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
}
