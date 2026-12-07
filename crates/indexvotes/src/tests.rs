use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use chrono::{DateTime, Utc};
use rt_core::accounts::Identity;
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

use crate::*;

#[derive(Default)]
struct MemoryStore(Mutex<HashMap<Uuid, HashMap<Scope, Answer>>>);

#[async_trait]
impl Store for MemoryStore {
    async fn tallies(&self, viewer: Option<Uuid>) -> Result<Tallies, Error> {
        let mut tallies = Tallies::new();
        for (account, scopes) in self.0.lock().unwrap().iter() {
            for (scope, answer) in scopes {
                let tally = tallies.entry(*scope).or_default();
                match answer {
                    Answer::Buy => tally.buy += 1,
                    Answer::Rent => tally.rent += 1,
                }
                if viewer == Some(*account) {
                    tally.mine = Some(*answer);
                }
            }
        }
        Ok(tallies)
    }

    async fn vote(
        &self,
        actor: Uuid,
        scope: Scope,
        answer: Answer,
        _: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut ballots = self.0.lock().unwrap();
        ballots.entry(actor).or_default().insert(scope, answer);
        Ok(())
    }

    async fn unvote(&self, actor: Uuid, scope: Scope) -> Result<(), Error> {
        if let Some(scopes) = self.0.lock().unwrap().get_mut(&actor) {
            scopes.remove(&scope);
        }
        Ok(())
    }
}

fn service() -> IndexVoteService {
    IndexVoteService::new(Arc::new(MemoryStore::default()))
}

#[tokio::test]
async fn city_vote_counts_toward_national_total() {
    let service = service();
    service.vote(Uuid::new_v4(), "PHX", "buy").await.unwrap();
    let tallies = service.vote(Uuid::new_v4(), "AUS", "rent").await.unwrap();
    assert_eq!(tallies[&Scope::Phoenix].buy, 1);
    assert_eq!(tallies[&Scope::Austin].rent, 1);
    let national = tallies[&Scope::National];
    assert_eq!((national.buy, national.rent, national.mine), (1, 1, None));
}

#[tokio::test]
async fn national_vote_is_the_viewers_own_national_answer() {
    let tallies = service().vote(Uuid::new_v4(), "US", "buy").await.unwrap();
    let national = tallies[&Scope::National];
    assert_eq!((national.buy, national.mine), (1, Some(Answer::Buy)));
}

#[tokio::test]
async fn changing_a_vote_replaces_it() {
    let service = service();
    let ravi = Uuid::new_v4();
    service.vote(ravi, "PHX", "buy").await.unwrap();
    let tallies = service.vote(ravi, "PHX", "rent").await.unwrap();
    let phoenix = tallies[&Scope::Phoenix];
    assert_eq!(
        (phoenix.buy, phoenix.rent, phoenix.mine),
        (0, 1, Some(Answer::Rent))
    );
}

#[tokio::test]
async fn unvote_takes_the_vote_back() {
    let service = service();
    let ravi = Uuid::new_v4();
    service.vote(ravi, "PHX", "buy").await.unwrap();
    let tallies = service.unvote(ravi, "PHX").await.unwrap();
    let phoenix = tallies[&Scope::Phoenix];
    assert_eq!((phoenix.buy, phoenix.mine), (0, None));
}

#[tokio::test]
async fn every_scope_is_present_even_with_no_votes() {
    let tallies = service().tallies(None).await.unwrap();
    assert_eq!(tallies.len(), ALL_SCOPES.len());
}

#[tokio::test]
async fn vote_rejects_unknown_scope_and_answer() {
    let service = service();
    assert!(service.vote(Uuid::new_v4(), "NYC", "buy").await.is_err());
    assert!(service.vote(Uuid::new_v4(), "PHX", "pass").await.is_err());
}

#[tokio::test]
async fn vote_normalises_case_and_space() {
    let tallies = service()
        .vote(Uuid::new_v4(), " phx ", " BUY ")
        .await
        .unwrap();
    assert_eq!(tallies[&Scope::Phoenix].buy, 1);
}

async fn send(
    app: &Router,
    method: Method,
    uri: &str,
    actor: Option<Uuid>,
    body: &str,
) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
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
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn http_reads_are_public_and_writes_need_a_session() {
    let service = Arc::new(service());
    let voter = Uuid::new_v4();
    service.vote(voter, "PHX", "buy").await.unwrap();
    let handler = Arc::new(HttpHandler::new(service));
    let app = public_routes(handler.clone()).merge(routes(handler));

    let (_, text) = send(&app, Method::GET, "/api/v1/index-votes", Some(voter), "").await;
    let body: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(body["scopes"]["PHX"]["mine"], "buy");
    assert_eq!(body["scopes"]["US"]["buy"], 1);

    let (_, text) = send(&app, Method::GET, "/api/v1/index-votes", None, "").await;
    let empty = r#"{"buy":0,"rent":0,"mine":""}"#;
    let one = r#"{"buy":1,"rent":0,"mine":""}"#;
    assert_eq!(
        text,
        format!(
            "{{\"scopes\":{{\"AUS\":{empty},\"DFW\":{empty},\"IND\":{empty},\"LAS\":{empty},\"PHX\":{one},\"US\":{one}}}}}\n"
        )
    );

    let uri = "/api/v1/index-votes/PHX";
    let (status, _) = send(&app, Method::PUT, uri, None, r#"{"answer":"buy"}"#).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
