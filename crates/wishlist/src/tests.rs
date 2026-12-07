use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use chrono::{TimeZone, Utc};
use rt_core::accounts::Identity;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::*;

#[derive(Default)]
struct MemoryStore(Mutex<HashMap<Uuid, Vec<Item>>>);

impl MemoryStore {
    fn full_for(actor: Uuid) -> Arc<Self> {
        let store = Self::default();
        let items = (0..MAX_ITEMS)
            .map(|_| home(&Uuid::new_v4().to_string()))
            .collect();
        store.0.lock().unwrap().insert(actor, items);
        Arc::new(store)
    }
}

#[async_trait]
impl Store for MemoryStore {
    async fn list(&self, actor: Uuid) -> Result<Vec<Item>, Error> {
        let items = self.0.lock().unwrap();
        Ok(items
            .get(&actor)
            .into_iter()
            .flatten()
            .rev()
            .cloned()
            .collect())
    }

    async fn save(&self, actor: Uuid, item: &Item, limit: i64) -> Result<(), Error> {
        let mut all = self.0.lock().unwrap();
        let items = all.entry(actor).or_default();
        if let Some(existing) = items
            .iter_mut()
            .find(|existing| existing.listing_id == item.listing_id)
        {
            *existing = item.clone();
            return Ok(());
        }
        if i64::try_from(items.len()).unwrap() >= limit {
            return Err(Error::Full);
        }
        items.push(item.clone());
        Ok(())
    }

    async fn remove(&self, actor: Uuid, listing_id: &str) -> Result<(), Error> {
        if let Some(items) = self.0.lock().unwrap().get_mut(&actor) {
            items.retain(|item| item.listing_id != listing_id);
        }
        Ok(())
    }
}

fn service() -> WishlistService {
    WishlistService::new(Arc::new(MemoryStore::default()))
}

fn home(id: &str) -> Item {
    Item {
        listing_id: id.into(),
        market: "PHX".into(),
        title: "12 Elm St".into(),
        specs: "3 bd · 2 ba · Mesa".into(),
        price: 425_000,
        ..Item::default()
    }
}

#[tokio::test]
async fn saving_a_home_adds_it_to_the_wishlist() {
    let items = service().save(Uuid::new_v4(), home("a")).await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0].listing_id.as_str(), items[0].price),
        ("a", 425_000)
    );
}

#[tokio::test]
async fn saving_the_same_home_twice_keeps_one_copy_with_the_latest_price() {
    let service = service();
    let ravi = Uuid::new_v4();
    service.save(ravi, home("a")).await.unwrap();
    let cut = Item {
        price: 399_000,
        ..home("a")
    };
    let items = service.save(ravi, cut).await.unwrap();
    assert_eq!((items.len(), items[0].price), (1, 399_000));
}

#[tokio::test]
async fn each_member_has_their_own_wishlist() {
    let service = service();
    service.save(Uuid::new_v4(), home("a")).await.unwrap();
    assert!(service.list(Uuid::new_v4()).await.unwrap().is_empty());
}

#[tokio::test]
async fn newest_saved_home_comes_first() {
    let service = service();
    let ravi = Uuid::new_v4();
    service.save(ravi, home("a")).await.unwrap();
    let items = service.save(ravi, home("b")).await.unwrap();
    assert_eq!((items.len(), items[0].listing_id.as_str()), (2, "b"));
}

#[tokio::test]
async fn remove_takes_the_home_off_the_wishlist() {
    let service = service();
    let ravi = Uuid::new_v4();
    service.save(ravi, home("a")).await.unwrap();
    assert!(service.remove(ravi, "a").await.unwrap().is_empty());
}

#[tokio::test]
async fn removing_a_home_that_was_never_saved_is_fine() {
    assert!(service().remove(Uuid::new_v4(), "ghost").await.is_ok());
}

#[tokio::test]
async fn save_stamps_the_time_it_was_saved() {
    let mut service = service();
    let at = Utc.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap();
    service.now = Arc::new(move || at);
    let items = service.save(Uuid::new_v4(), home("a")).await.unwrap();
    assert_eq!(items[0].saved_at, at);
}

type Spoil = (&'static str, fn(&mut Item));

#[tokio::test]
async fn save_rejects_bad_input() {
    let cases: [Spoil; 6] = [
        ("blank id", |item| item.listing_id = "  ".into()),
        ("unknown market", |item| item.market = "NYC".into()),
        ("free home", |item| item.price = 0),
        ("long title", |item| item.title = "a".repeat(201)),
        ("long specs", |item| item.specs = "a".repeat(121)),
        ("long image", |item| item.image = "a".repeat(2049)),
    ];
    for (name, spoil) in cases {
        let mut item = home("a");
        spoil(&mut item);
        let result = service().save(Uuid::new_v4(), item).await;
        assert!(result.is_err(), "{name}");
    }
}

#[tokio::test]
async fn save_normalises_market_case_and_space() {
    let item = Item {
        market: " phx ".into(),
        ..home(" a ")
    };
    let items = service().save(Uuid::new_v4(), item).await.unwrap();
    assert_eq!(items[0].market, "PHX");
    assert_eq!(items[0].listing_id, "a");
}

#[tokio::test]
async fn a_full_wishlist_refuses_another_home_but_still_updates_a_saved_one() {
    let ravi = Uuid::new_v4();
    let store = MemoryStore::full_for(ravi);
    let service = WishlistService::new(store.clone());
    let refused = service.save(ravi, home("one-more")).await;
    assert!(matches!(refused, Err(Error::Full)));
    let mut saved = store.0.lock().unwrap()[&ravi][0].clone();
    saved.price += 1;
    assert!(service.save(ravi, saved).await.is_ok());
}

fn app(service: WishlistService) -> Router {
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
    for (method, uri) in [
        (Method::GET, "/api/v1/wishlist"),
        (Method::PUT, "/api/v1/wishlist/a"),
        (Method::DELETE, "/api/v1/wishlist/a"),
    ] {
        let (status, _) = send(&app, method, uri, None, "{}").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
    }
}

#[tokio::test]
async fn http_save_list_remove_round_trip() {
    let app = app(service());
    let ravi = Some(Uuid::new_v4());
    let body = r#"{"market":"PHX","title":"12 Elm St","specs":"3 bd","image":"","price":425000}"#;

    let (status, _) = send(&app, Method::PUT, "/api/v1/wishlist/a%2Fb", ravi, body).await;
    assert_eq!(status, StatusCode::OK);

    let (_, listed) = send(&app, Method::GET, "/api/v1/wishlist", ravi, "").await;
    assert_eq!(listed["items"][0]["listing_id"], "a/b");
    assert!(
        listed["items"][0]["saved_at"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );

    let (_, removed) = send(&app, Method::DELETE, "/api/v1/wishlist/a%2Fb", ravi, "").await;
    assert_eq!(removed, json!({"items": []}));
}

#[tokio::test]
async fn http_rejects_bad_saves() {
    let app = app(service());
    let ravi = Some(Uuid::new_v4());
    let oversized = format!(r#"{{"title":"{}"}}"#, "a".repeat(9000));
    for body in [
        r#"{"market":"NYC","title":"x","specs":"","image":"","price":1}"#,
        r#"{"market":"PHX","title":"x","specs":"","image":"","price":1,"owner":"me"}"#,
        r#"{"market":"PHX","price":1.5}"#,
        "nope",
        &oversized,
    ] {
        let (status, _) = send(&app, Method::PUT, "/api/v1/wishlist/a", ravi, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn http_full_wishlist_is_a_conflict() {
    let ravi = Uuid::new_v4();
    let app = app(WishlistService::new(MemoryStore::full_for(ravi)));
    let body = r#"{"market":"PHX","title":"x","specs":"","image":"","price":1}"#;
    let (status, error) = send(&app, Method::PUT, "/api/v1/wishlist/new", Some(ravi), body).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        error["error"],
        "your wishlist is full, remove a home to save another"
    );
}
