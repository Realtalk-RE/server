use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use chrono::{DateTime, TimeZone, Utc};
use rt_core::accounts::Identity;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::domain::like_pattern;
use crate::*;

struct Row {
    id: Uuid,
    owner: Uuid,
    pro: Uuid,
    status: Status,
    created_at: DateTime<Utc>,
    responded_at: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct MemoryStore {
    pros: Mutex<Vec<Pro>>,
    invites: Mutex<Vec<Row>>,
}

impl MemoryStore {
    fn person(&self, id: Uuid) -> Person {
        let pros = self.pros.lock().unwrap();
        let pro = pros.iter().find(|pro| pro.id == id);
        Person {
            id,
            name: pro.map_or("A RealTalk member".into(), |pro| pro.name.clone()),
            role: pro.map(|pro| pro.role.clone()).unwrap_or_default(),
            market: pro.map(|pro| pro.market.clone()).unwrap_or_default(),
            avatar_url: String::new(),
        }
    }
}

#[async_trait]
impl Store for MemoryStore {
    async fn pro(&self, actor: Uuid) -> Result<Option<Pro>, Error> {
        Ok(self
            .pros
            .lock()
            .unwrap()
            .iter()
            .find(|pro| pro.id == actor)
            .cloned())
    }

    async fn save_pro(&self, actor: Uuid, pro: &Pro, _: DateTime<Utc>) -> Result<(), Error> {
        let mut pros = self.pros.lock().unwrap();
        pros.retain(|existing| existing.id != actor);
        pros.push(pro.clone());
        Ok(())
    }

    async fn remove_pro(&self, actor: Uuid) -> Result<(), Error> {
        self.pros.lock().unwrap().retain(|pro| pro.id != actor);
        self.invites.lock().unwrap().retain(|row| row.pro != actor);
        Ok(())
    }

    async fn search(&self, actor: Uuid, search: &Search) -> Result<Vec<SearchResult>, Error> {
        let words = search.words.to_lowercase();
        let ids: Vec<Uuid> = self
            .pros
            .lock()
            .unwrap()
            .iter()
            .filter(|pro| pro.id != actor)
            .filter(|pro| search.role.is_empty() || pro.role == search.role)
            .filter(|pro| {
                format!("{} {}", pro.name, pro.market)
                    .to_lowercase()
                    .contains(&words)
            })
            .map(|pro| pro.id)
            .collect();
        let invites = self.invites.lock().unwrap();
        Ok(ids
            .into_iter()
            .take(usize::try_from(search.limit).unwrap())
            .map(|id| SearchResult {
                person: self.person(id),
                invite: invites
                    .iter()
                    .find(|row| row.owner == actor && row.pro == id)
                    .map(|row| (row.id, row.status)),
            })
            .collect())
    }

    async fn squad(&self, actor: Uuid, _: i64) -> Result<Squad, Error> {
        let invites = self.invites.lock().unwrap();
        let mut squad = Squad::default();
        for row in invites.iter().rev() {
            let mine = row.owner == actor;
            if !mine && (row.pro != actor || row.status == Status::Declined) {
                continue;
            }
            let invite = Invite {
                id: row.id,
                status: row.status,
                created_at: row.created_at,
                responded_at: row.responded_at,
                person: self.person(if mine { row.pro } else { row.owner }),
            };
            match (mine, row.status) {
                (true, Status::Accepted) => squad.members.push(invite),
                (true, _) => squad.sent.push(invite),
                (false, Status::Pending) => squad.received.push(invite),
                (false, _) => squad.joined.push(invite),
            }
        }
        Ok(squad)
    }

    async fn invite(
        &self,
        actor: Uuid,
        id: Uuid,
        pro_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), Error> {
        if !self.pros.lock().unwrap().iter().any(|pro| pro.id == pro_id) {
            return Err(Error::NotFound);
        }
        let mut invites = self.invites.lock().unwrap();
        if invites
            .iter()
            .any(|row| row.owner == actor && row.pro == pro_id)
        {
            return Err(Error::Duplicate);
        }
        invites.push(Row {
            id,
            owner: actor,
            pro: pro_id,
            status: Status::Pending,
            created_at: now,
            responded_at: None,
        });
        Ok(())
    }

    async fn respond(
        &self,
        actor: Uuid,
        invite_id: Uuid,
        status: Status,
        now: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut invites = self.invites.lock().unwrap();
        let row = invites
            .iter_mut()
            .find(|row| row.id == invite_id && row.pro == actor && row.status == Status::Pending)
            .ok_or(Error::NotFound)?;
        row.status = status;
        row.responded_at = Some(now);
        Ok(())
    }

    async fn remove_invite(&self, actor: Uuid, invite_id: Uuid) -> Result<(), Error> {
        let mut invites = self.invites.lock().unwrap();
        let before = invites.len();
        invites.retain(|row| !(row.id == invite_id && (row.owner == actor || row.pro == actor)));
        if invites.len() == before {
            return Err(Error::NotFound);
        }
        Ok(())
    }
}

fn service() -> SquadService {
    SquadService::new(Arc::new(MemoryStore::default()))
}

fn lender(name: &str) -> Pro {
    Pro {
        role: "lender".into(),
        name: name.into(),
        market: "PHX".into(),
        ..Pro::default()
    }
}

async fn listed(service: &SquadService, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    service.save_me(id, lender(name)).await.unwrap();
    id
}

#[tokio::test]
async fn a_member_lists_themselves_as_a_pro() {
    let service = service();
    let dana = Uuid::new_v4();
    let pro = Pro {
        role: " Lender ".into(),
        name: "  Dana   Ruiz ".into(),
        market: "phx".into(),
        ..Pro::default()
    };
    let saved = service.save_me(dana, pro).await.unwrap().unwrap();
    assert_eq!(
        (
            saved.id,
            saved.role.as_str(),
            saved.name.as_str(),
            saved.market.as_str()
        ),
        (dana, "lender", "Dana Ruiz", "PHX")
    );
    assert!(service.remove_me(dana).await.unwrap().is_none());
    assert!(service.me(dana).await.unwrap().is_none());
}

type Spoil = (&'static str, fn(&mut Pro));

#[tokio::test]
async fn a_pro_listing_rejects_bad_input() {
    let cases: [Spoil; 4] = [
        ("unknown role", |pro| pro.role = "wholesaler".into()),
        ("unknown market", |pro| pro.market = "NYC".into()),
        ("short name", |pro| pro.name = "D".into()),
        ("long name", |pro| pro.name = "a".repeat(81)),
    ];
    for (name, spoil) in cases {
        let mut pro = lender("Dana Ruiz");
        spoil(&mut pro);
        let result = service().save_me(Uuid::new_v4(), pro).await;
        assert!(matches!(result, Err(Error::Invalid(_))), "{name}");
    }
}

#[tokio::test]
async fn an_invite_waits_until_the_pro_accepts() {
    let service = service();
    let owner = Uuid::new_v4();
    let dana = listed(&service, "Dana Ruiz").await;

    let sent = service.invite(owner, dana).await.unwrap();
    assert_eq!((sent.sent.len(), sent.members.len()), (1, 0));
    assert_eq!(sent.sent[0].status, Status::Pending);

    let inbox = service.squad(dana).await.unwrap();
    assert_eq!(inbox.received.len(), 1);
    let joined = service.accept(dana, inbox.received[0].id).await.unwrap();
    assert_eq!((joined.received.len(), joined.joined.len()), (0, 1));

    let squad = service.squad(owner).await.unwrap();
    assert_eq!((squad.sent.len(), squad.members.len()), (0, 1));
    assert_eq!(squad.members[0].person.name, "Dana Ruiz");
}

#[tokio::test]
async fn a_declined_invite_stays_with_the_sender_only() {
    let service = service();
    let owner = Uuid::new_v4();
    let dana = listed(&service, "Dana Ruiz").await;
    let invite = service.invite(owner, dana).await.unwrap().sent[0].id;

    let after = service.decline(dana, invite).await.unwrap();
    assert!(after.received.is_empty() && after.joined.is_empty());
    let squad = service.squad(owner).await.unwrap();
    assert_eq!(squad.sent[0].status, Status::Declined);
    assert!(squad.members.is_empty());
}

#[tokio::test]
async fn only_the_invited_pro_can_answer_and_only_once() {
    let service = service();
    let owner = Uuid::new_v4();
    let dana = listed(&service, "Dana Ruiz").await;
    let invite = service.invite(owner, dana).await.unwrap().sent[0].id;

    assert!(matches!(
        service.accept(owner, invite).await,
        Err(Error::NotFound)
    ));
    service.decline(dana, invite).await.unwrap();
    assert!(matches!(
        service.accept(dana, invite).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn invites_refuse_yourself_repeats_and_strangers() {
    let service = service();
    let owner = Uuid::new_v4();
    let dana = listed(&service, "Dana Ruiz").await;
    assert!(matches!(
        service.invite(dana, dana).await,
        Err(Error::Invalid(_))
    ));
    service.invite(owner, dana).await.unwrap();
    assert!(matches!(
        service.invite(owner, dana).await,
        Err(Error::Duplicate)
    ));
    assert!(matches!(
        service.invite(owner, Uuid::new_v4()).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn either_side_can_remove_an_invite() {
    let service = service();
    let owner = Uuid::new_v4();
    let dana = listed(&service, "Dana Ruiz").await;
    let invite = service.invite(owner, dana).await.unwrap().sent[0].id;
    service.accept(dana, invite).await.unwrap();
    assert!(
        service
            .remove(dana, invite)
            .await
            .unwrap()
            .joined
            .is_empty()
    );
    assert!(service.squad(owner).await.unwrap().members.is_empty());
    assert!(matches!(
        service.remove(owner, invite).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn search_shows_each_pros_invite_state_and_hides_yourself() {
    let service = service();
    let owner = listed(&service, "Owner Self").await;
    let dana = listed(&service, "Dana Ruiz").await;
    listed(&service, "Lee Park").await;
    service.invite(owner, dana).await.unwrap();

    let found = service
        .search(
            owner,
            Search {
                role: "lender".into(),
                ..Search::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(found.len(), 2);
    let dana_row = found.iter().find(|row| row.person.id == dana).unwrap();
    assert_eq!(
        dana_row.invite.map(|(_, status)| status),
        Some(Status::Pending)
    );

    let by_name = service
        .search(
            owner,
            Search {
                words: "lee".into(),
                ..Search::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(by_name.len(), 1);
}

#[tokio::test]
async fn search_caps_the_limit_and_rejects_unknown_roles() {
    let checked = |limit| {
        crate::domain::validate_search(Search {
            limit,
            ..Search::default()
        })
        .unwrap()
        .limit
    };
    assert_eq!(checked(0), DEFAULT_SEARCH_LIMIT);
    assert_eq!(checked(i64::MAX), MAX_SEARCH_LIMIT);
    assert!(
        service()
            .search(
                Uuid::new_v4(),
                Search {
                    role: "wizard".into(),
                    ..Search::default()
                }
            )
            .await
            .is_err()
    );
}

#[test]
fn like_patterns_treat_wildcards_as_text() {
    assert_eq!(like_pattern("50%_off\\"), "%50\\%\\_off\\\\%");
}

#[tokio::test]
async fn answers_are_stamped_with_the_clock() {
    let mut service = service();
    let at = Utc.with_ymd_and_hms(2026, 12, 12, 9, 0, 0).unwrap();
    service.now = Arc::new(move || at);
    let owner = Uuid::new_v4();
    let dana = listed(&service, "Dana Ruiz").await;
    let invite = service.invite(owner, dana).await.unwrap().sent[0].id;
    let joined = service.accept(dana, invite).await.unwrap();
    assert_eq!(joined.joined[0].responded_at, Some(at));
}

fn app(service: SquadService) -> Router {
    routes(Arc::new(HttpHandler::new(Arc::new(service))))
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

#[tokio::test]
async fn http_needs_a_session() {
    let app = app(service());
    let id = Uuid::new_v4();
    for (method, uri) in [
        (Method::GET, "/api/v1/squad".to_string()),
        (Method::GET, "/api/v1/squad/me".to_string()),
        (Method::PUT, "/api/v1/squad/me".to_string()),
        (Method::DELETE, "/api/v1/squad/me".to_string()),
        (Method::GET, "/api/v1/squad/pros".to_string()),
        (Method::POST, "/api/v1/squad/invites".to_string()),
        (Method::DELETE, format!("/api/v1/squad/invites/{id}")),
        (Method::POST, format!("/api/v1/squad/invites/{id}/accept")),
        (Method::POST, format!("/api/v1/squad/invites/{id}/decline")),
    ] {
        let (status, _) = send(&app, method, &uri, None, "{}").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
    }
}

#[tokio::test]
async fn http_invite_then_accept_round_trip() {
    let app = app(service());
    let owner = Some(Uuid::new_v4());
    let dana_id = Uuid::new_v4();
    let dana = Some(dana_id);

    let (status, me) = send(
        &app,
        Method::PUT,
        "/api/v1/squad/me",
        dana,
        r#"{"role":"lender","name":"Dana Ruiz","market":"PHX"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        me["pro"],
        json!({"role":"lender","name":"Dana Ruiz","market":"PHX"})
    );

    let (_, found) = send(
        &app,
        Method::GET,
        "/api/v1/squad/pros?role=lender&q=dana+r",
        owner,
        "",
    )
    .await;
    assert_eq!(found["pros"][0]["name"], "Dana Ruiz");
    assert_eq!(found["pros"][0]["invite"], Value::Null);

    let body = json!({ "pro_id": dana_id }).to_string();
    let (status, sent) = send(&app, Method::POST, "/api/v1/squad/invites", owner, &body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sent["sent"][0]["status"], "pending");
    assert_eq!(sent["sent"][0]["responded_at"], Value::Null);

    let (status, _) = send(&app, Method::POST, "/api/v1/squad/invites", owner, &body).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (_, inbox) = send(&app, Method::GET, "/api/v1/squad", dana, "").await;
    let invite = inbox["received"][0]["id"].as_str().unwrap().to_string();
    let accept = format!("/api/v1/squad/invites/{invite}/accept");
    let (status, _) = send(&app, Method::POST, &accept, dana, "").await;
    assert_eq!(status, StatusCode::OK);

    let (_, squad) = send(&app, Method::GET, "/api/v1/squad", owner, "").await;
    assert_eq!(squad["members"][0]["person"]["name"], "Dana Ruiz");
    assert_eq!(squad["members"][0]["status"], "accepted");
}

#[tokio::test]
async fn http_rejects_bad_ids_and_bodies() {
    let app = app(service());
    let actor = Some(Uuid::new_v4());
    let (status, _) = send(
        &app,
        Method::POST,
        "/api/v1/squad/invites",
        actor,
        r#"{"pro_id":"nope"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        &app,
        Method::POST,
        "/api/v1/squad/invites/nope/accept",
        actor,
        "",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &app,
        Method::PUT,
        "/api/v1/squad/me",
        actor,
        r#"{"role":"lender","extra":1}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
