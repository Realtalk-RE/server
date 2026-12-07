use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use chrono::{DateTime, Duration, TimeZone, Utc};
use rt_core::accounts::Identity;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::*;

#[derive(Default)]
struct Memory {
    polls: HashMap<Uuid, Poll>,
    votes: HashMap<Uuid, HashMap<Uuid, Reason>>,
    profiles: HashMap<Uuid, String>,
}

#[derive(Default)]
struct MemoryStore(Mutex<Memory>);

impl MemoryStore {
    fn add_profile(&self, account: Uuid, handle: &str) {
        self.0
            .lock()
            .unwrap()
            .profiles
            .insert(account, handle.to_string());
    }
}

impl Memory {
    fn view(&self, viewer: Option<Uuid>, mut poll: Poll) -> Poll {
        for (account, vote) in self.votes.get(&poll.id).into_iter().flatten() {
            match vote.answer {
                Some(Answer::Buy) => poll.counts.buy += 1,
                Some(Answer::Pass) => poll.counts.pass += 1,
                Some(Answer::Counter) => poll.counts.counter += 1,
                None => {}
            }
            if viewer == Some(*account) {
                poll.mine = vote.answer;
                poll.my_reason = vote.text.clone();
            }
            if !vote.text.is_empty() {
                poll.reasons.push(vote.clone());
            }
        }
        poll
    }

    fn open(&self, id: Uuid, at: DateTime<Utc>) -> Result<(), Error> {
        let poll = self.polls.get(&id).ok_or(Error::NotFound)?;
        if at >= poll.closes_at {
            return Err(Error::Closed);
        }
        Ok(())
    }
}

#[async_trait]
impl Store for MemoryStore {
    async fn list(&self, viewer: Option<Uuid>, market: &str, _: i64) -> Result<Vec<Poll>, Error> {
        let memory = self.0.lock().unwrap();
        Ok(memory
            .polls
            .values()
            .filter(|poll| market.is_empty() || poll.market == market)
            .map(|poll| memory.view(viewer, poll.clone()))
            .collect())
    }

    async fn get(&self, viewer: Option<Uuid>, id: Uuid) -> Result<Poll, Error> {
        let memory = self.0.lock().unwrap();
        let poll = memory.polls.get(&id).ok_or(Error::NotFound)?;
        Ok(memory.view(viewer, poll.clone()))
    }

    async fn create(&self, record: &PollRecord) -> Result<(), Error> {
        let mut memory = self.0.lock().unwrap();
        let handle = memory
            .profiles
            .get(&record.author_id)
            .cloned()
            .ok_or(Error::ProfileMissing)?;
        memory.polls.insert(
            record.id,
            Poll {
                id: record.id,
                author_handle: handle,
                author_avatar: String::new(),
                market: record.market.clone(),
                prompt: record.prompt.clone(),
                property: record.property.clone(),
                created_at: record.created,
                closes_at: record.closes,
                counts: Counts::default(),
                mine: None,
                my_reason: String::new(),
                reasons: Vec::new(),
            },
        );
        Ok(())
    }

    async fn delete(&self, _: Uuid, id: Uuid) -> Result<(), Error> {
        self.0.lock().unwrap().polls.remove(&id);
        Ok(())
    }

    async fn vote(
        &self,
        actor: Uuid,
        id: Uuid,
        answer: Answer,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut memory = self.0.lock().unwrap();
        memory.open(id, at)?;
        let handle = memory.profiles.get(&actor).cloned().unwrap_or_default();
        let vote = memory
            .votes
            .entry(id)
            .or_default()
            .entry(actor)
            .or_insert(Reason {
                account_id: actor,
                handle,
                avatar_url: String::new(),
                answer: None,
                text: String::new(),
                at,
            });
        if vote.answer != Some(answer) {
            vote.text.clear();
        }
        vote.answer = Some(answer);
        Ok(())
    }

    async fn unvote(&self, actor: Uuid, id: Uuid, at: DateTime<Utc>) -> Result<(), Error> {
        let mut memory = self.0.lock().unwrap();
        memory.open(id, at)?;
        if let Some(votes) = memory.votes.get_mut(&id) {
            votes.remove(&actor);
        }
        Ok(())
    }

    async fn set_reason(
        &self,
        actor: Uuid,
        id: Uuid,
        text: &str,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut memory = self.0.lock().unwrap();
        memory.open(id, at)?;
        let vote = memory
            .votes
            .get_mut(&id)
            .and_then(|votes| votes.get_mut(&actor))
            .ok_or(Error::NoVote)?;
        vote.text = text.to_string();
        Ok(())
    }
}

fn test_service() -> (Arc<Service>, Arc<MemoryStore>, Arc<Mutex<DateTime<Utc>>>) {
    let store = Arc::new(MemoryStore::default());
    let now = Arc::new(Mutex::new(
        Utc.with_ymd_and_hms(2026, 11, 15, 12, 0, 0).unwrap(),
    ));
    let mut service = Service::new(store.clone());
    let clock = now.clone();
    service.now = Arc::new(move || *clock.lock().unwrap());
    (Arc::new(service), store, now)
}

fn valid_poll() -> NewPoll {
    NewPoll {
        market: "phx".into(),
        prompt: " Would you buy this? Seller cut $12.5k. ".into(),
        property: Property {
            listing_id: "12-Main-St,-Mesa,-AZ-85201".into(),
            image: "https://example.com/house.jpg".into(),
            image_alt: "Ranch house".into(),
            price: 412_500,
            original_price: 425_000,
            specs: "3 bd · 2 ba · Mesa".into(),
        },
        days: 0,
    }
}

#[tokio::test]
async fn poll_lifecycle() {
    let (service, store, now) = test_service();
    let (author, voter) = (Uuid::new_v4(), Uuid::new_v4());
    store.add_profile(author, "dana_flips");
    store.add_profile(voter, "ravi_fourplex");

    let poll = service.create(author, valid_poll()).await.unwrap();
    assert_eq!(poll.market, "PHX");
    assert_eq!(poll.prompt, "Would you buy this? Seller cut $12.5k.");
    assert_eq!(poll.days_left(service.now()), DEFAULT_DAYS);

    let early = service
        .set_reason(voter, poll.id, "Negative cash flow.")
        .await;
    assert!(matches!(early, Err(Error::NoVote)));

    let voted = service.vote(voter, poll.id, "PASS").await.unwrap();
    assert_eq!((voted.mine, voted.counts.pass), (Some(Answer::Pass), 1));
    let reasoned = service
        .set_reason(voter, poll.id, "  Negative   cash flow. ")
        .await
        .unwrap();
    assert_eq!(reasoned.my_reason, "Negative cash flow.");

    let changed = service.vote(voter, poll.id, "counter").await.unwrap();
    assert_eq!(changed.my_reason, "");
    assert_eq!((changed.counts.counter, changed.counts.pass), (1, 0));

    let unvoted = service.unvote(voter, poll.id).await.unwrap();
    assert_eq!((unvoted.mine, unvoted.counts.counter), (None, 0));

    *now.lock().unwrap() += Duration::days(DEFAULT_DAYS);
    let late = service.vote(voter, poll.id, "buy").await;
    assert!(matches!(late, Err(Error::Closed)));
}

type Mutation = (&'static str, fn(&mut NewPoll));

#[tokio::test]
async fn create_validation() {
    let cases: [Mutation; 7] = [
        ("market", |p| p.market = "NYC".into()),
        ("empty prompt", |p| p.prompt = "  ".into()),
        ("long prompt", |p| p.prompt = "a".repeat(281)),
        ("no price", |p| p.property.price = 0),
        ("cut", |p| p.property.original_price = 1),
        ("image", |p| p.property.image = "javascript:alert(1)".into()),
        ("days", |p| p.days = 15),
    ];
    for (name, mutate) in cases {
        let (service, store, _) = test_service();
        let author = Uuid::new_v4();
        store.add_profile(author, "dana");
        let mut input = valid_poll();
        mutate(&mut input);
        let result = service.create(author, input).await;
        assert!(matches!(result, Err(Error::Invalid(_))), "{name}");
    }
}

#[tokio::test]
async fn vote_rejects_unknown_answer() {
    let (service, _, _) = test_service();
    let result = service.vote(Uuid::new_v4(), Uuid::new_v4(), "maybe").await;
    assert!(matches!(result, Err(Error::Invalid(_))));
}

#[test]
fn counts_without() {
    let counts = Counts {
        buy: 3,
        pass: 0,
        counter: 1,
    };
    assert_eq!(
        counts.without(Some(Answer::Buy)),
        Counts {
            buy: 2,
            pass: 0,
            counter: 1
        }
    );
    assert_eq!(counts.without(Some(Answer::Pass)).pass, 0);
    assert_eq!(counts.without(None), counts);
}

#[test]
fn image_urls_follow_go_url_parsing() {
    for accepted in [
        "/design/homes/x.svg",
        "https://example.com/a%20b.jpg?x=%zz",
        "HTTPS://user:pw@example.com:8443/a",
        "https://[2001:db8::1]:443/a",
        "https://:443",
    ] {
        assert!(crate::domain::valid_image_url(accepted), "{accepted}");
    }
    for refused in [
        "//example.com/a",
        "http://example.com/a",
        "https:/example.com",
        "https:example.com",
        "https:///a",
        "https://exa mple.com",
        "https://example.com:port",
        "https://a:1:2",
        "https://example.com/%zz",
        "https://%41.com",
        "https://[127.0.0.1]",
    ] {
        assert!(!crate::domain::valid_image_url(refused), "{refused}");
    }
}

async fn send(
    app: &Router,
    method: Method,
    uri: &str,
    actor: Option<Uuid>,
    body: &str,
) -> (StatusCode, Value) {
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
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn app(service: Arc<Service>) -> Router {
    let handler = Arc::new(HttpHandler::new(service));
    public_routes(handler.clone()).merge(routes(handler))
}

#[tokio::test]
async fn http_counts_leave_out_the_viewers_vote() {
    let (service, store, _) = test_service();
    let (author, voter) = (Uuid::new_v4(), Uuid::new_v4());
    store.add_profile(author, "dana");
    store.add_profile(voter, "ravi");
    let poll = service.create(author, valid_poll()).await.unwrap();
    service.vote(author, poll.id, "buy").await.unwrap();
    service.vote(voter, poll.id, "buy").await.unwrap();
    let app = app(service);
    let uri = format!("/api/v1/deal-polls/{}", poll.id);

    let (_, body) = send(&app, Method::GET, &uri, Some(voter), "").await;
    let view = &body["poll"];
    assert_eq!(view["pick"], "buy");
    assert_eq!(view["counts"]["buy"], 1);
    assert_eq!(view["days_left"], 3);
    assert_eq!(view["verified"], false);
    assert_eq!(view["reasons"], json!([]));
    assert_eq!(view["created_at"], "2026-11-15T12:00:00Z");

    let (_, body) = send(&app, Method::GET, &uri, None, "").await;
    assert_eq!(body["poll"]["pick"], "");
    assert_eq!(body["poll"]["counts"]["buy"], 2);

    let vote = format!("{uri}/vote");
    let (status, _) = send(&app, Method::PUT, &vote, None, r#"{"answer":"buy"}"#).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn http_rejects_bad_input_like_go() {
    let (service, _, _) = test_service();
    let app = app(service);
    let actor = Some(Uuid::new_v4());

    let (status, body) = send(&app, Method::GET, "/api/v1/deal-polls/nope", None, "").await;
    assert_eq!(
        (status, &body["error"]),
        (StatusCode::NOT_FOUND, &json!("not found"))
    );

    let one_object = "request body must contain one JSON object";
    let cases = [
        (r#"{"owner":1}"#, "invalid JSON request"),
        ("[]", "invalid JSON request"),
        (r#"{"property":{"extra":1}}"#, "invalid JSON request"),
        (r#"{"property":[]}"#, "invalid JSON request"),
        ("{} {}", one_object),
        ("null", "market must be one of the markets RealTalk covers"),
        (
            r#"{"market":null,"property":null}"#,
            "market must be one of the markets RealTalk covers",
        ),
    ];
    for (input, message) in cases {
        let (status, body) = send(&app, Method::POST, "/api/v1/deal-polls", actor, input).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{input}");
        assert_eq!(body["error"], message, "{input}");
    }

    let (status, body) = send(&app, Method::GET, "/api/v1/deal-polls?limit=x", None, "").await;
    assert_eq!((status, body), (StatusCode::OK, json!({"polls": []})));
}
