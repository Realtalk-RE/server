use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use rt_core::accounts::Identity;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::*;

#[derive(Default)]
struct Memory {
    managers: HashMap<Uuid, Manager>,
    reviews: HashMap<Uuid, HashMap<Uuid, NewReview>>,
    reports: Vec<PriceReport>,
    zips: Vec<ZipSummary>,
    lines: Vec<PriceLine>,
    deals: HashMap<String, SharedDeal>,
}

#[derive(Default)]
struct MemoryStore(Mutex<Memory>);

impl Memory {
    fn roll_up(&self, viewer: Option<Uuid>, mut manager: Manager) -> Manager {
        for (author, review) in self.reviews.get(&manager.id).into_iter().flatten() {
            manager.reviews += 1;
            manager.months += review.months;
            manager.late_months += review.late_months;
            manager.ratings.pays_on_time += review.pays_on_time as f64;
            manager.ratings.no_surprise_fees += review.no_surprise_fees as f64;
            manager.ratings.answers_fast += review.answers_fast as f64;
            manager.ratings.good_tenants += review.good_tenants as f64;
            if viewer == Some(*author) {
                manager.mine = Some(Review {
                    author_id: *author,
                    handle: String::new(),
                    avatar_url: String::new(),
                    ratings: Ratings::default(),
                    doors: 0,
                    months: 0,
                    late_months: 0,
                    body: review.body.clone(),
                    updated_at: DateTime::UNIX_EPOCH,
                });
            }
        }
        if manager.reviews > 0 {
            let count = manager.reviews as f64;
            manager.ratings.pays_on_time /= count;
            manager.ratings.no_surprise_fees /= count;
            manager.ratings.answers_fast /= count;
            manager.ratings.good_tenants /= count;
        }
        manager
    }
}

#[async_trait]
impl Store for MemoryStore {
    async fn list_managers(
        &self,
        viewer: Option<Uuid>,
        market: &str,
    ) -> Result<Vec<Manager>, Error> {
        let memory = self.0.lock().unwrap();
        Ok(memory
            .managers
            .values()
            .filter(|manager| manager.market == market)
            .map(|manager| memory.roll_up(viewer, manager.clone()))
            .collect())
    }

    async fn get_manager(&self, viewer: Option<Uuid>, id: Uuid) -> Result<Manager, Error> {
        let memory = self.0.lock().unwrap();
        let manager = memory.managers.get(&id).ok_or(Error::NotFound)?;
        Ok(memory.roll_up(viewer, manager.clone()))
    }

    async fn create_manager(
        &self,
        _: Uuid,
        id: Uuid,
        input: &NewManager,
        _: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut memory = self.0.lock().unwrap();
        if memory.managers.values().any(|manager| {
            manager.market == input.market && manager.name.eq_ignore_ascii_case(&input.name)
        }) {
            return Err(Error::Duplicate);
        }
        memory.managers.insert(
            id,
            Manager {
                id,
                market: input.market.clone(),
                name: input.name.clone(),
                area: input.area.clone(),
                fees: input.fees.clone(),
                reviews: 0,
                ratings: Ratings::default(),
                months: 0,
                late_months: 0,
                featured: None,
                mine: None,
            },
        );
        Ok(())
    }

    async fn save_review(
        &self,
        actor: Uuid,
        manager_id: Uuid,
        input: &NewReview,
        _: DateTime<Utc>,
    ) -> Result<(), Error> {
        let mut memory = self.0.lock().unwrap();
        if !memory.managers.contains_key(&manager_id) {
            return Err(Error::NotFound);
        }
        memory
            .reviews
            .entry(manager_id)
            .or_default()
            .insert(actor, input.clone());
        Ok(())
    }

    async fn delete_review(&self, actor: Uuid, manager_id: Uuid) -> Result<(), Error> {
        if let Some(reviews) = self.0.lock().unwrap().reviews.get_mut(&manager_id) {
            reviews.remove(&actor);
        }
        Ok(())
    }

    async fn price_zips(&self) -> Result<Vec<ZipSummary>, Error> {
        Ok(self.0.lock().unwrap().zips.clone())
    }

    async fn price_summary(&self, _: &str) -> Result<Vec<PriceLine>, Error> {
        Ok(self.0.lock().unwrap().lines.clone())
    }

    async fn create_price_report(&self, report: &PriceReport) -> Result<(), Error> {
        self.0.lock().unwrap().reports.push(report.clone());
        Ok(())
    }

    async fn delete_price_report(&self, actor: Uuid, id: Uuid) -> Result<(), Error> {
        let mut memory = self.0.lock().unwrap();
        let position = memory
            .reports
            .iter()
            .position(|report| report.id == id && report.author == actor)
            .ok_or(Error::NotFound)?;
        memory.reports.remove(position);
        Ok(())
    }

    async fn create_shared_deal(&self, deal: &SharedDeal) -> Result<(), Error> {
        let mut memory = self.0.lock().unwrap();
        memory.deals.insert(deal.token.clone(), deal.clone());
        Ok(())
    }

    async fn get_shared_deal(&self, token: &str) -> Result<SharedDeal, Error> {
        let memory = self.0.lock().unwrap();
        memory.deals.get(token).cloned().ok_or(Error::NotFound)
    }

    async fn delete_shared_deal(&self, actor: Uuid, token: &str) -> Result<(), Error> {
        let mut memory = self.0.lock().unwrap();
        match memory.deals.get(token) {
            Some(deal) if deal.author_id == actor => {
                memory.deals.remove(token);
                Ok(())
            }
            _ => Err(Error::NotFound),
        }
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

fn good_review() -> NewReview {
    NewReview {
        pays_on_time: 2,
        no_surprise_fees: 2,
        answers_fast: 3,
        good_tenants: 3,
        doors: 2,
        months: 14,
        late_months: 5,
        body: " Late every third month. ".into(),
    }
}

fn manager_input(market: &str, name: &str) -> NewManager {
    NewManager {
        market: market.into(),
        name: name.into(),
        area: "Mesa, Tempe".into(),
        fees: String::new(),
    }
}

fn line(label: &str, value: &str) -> Line {
    Line {
        label: label.into(),
        value: value.into(),
    }
}

#[tokio::test]
async fn manager_review_flow() {
    let (service, _, _) = test_service();
    let (alice, bob) = (Uuid::new_v4(), Uuid::new_v4());

    let manager = service
        .add_manager(alice, manager_input("phx", "  Desert   Key PM "))
        .await
        .unwrap();
    assert_eq!(manager.name, "Desert Key PM");
    assert_eq!(manager.market, "PHX");
    let duplicate = service
        .add_manager(bob, manager_input("PHX", "desert key pm"))
        .await;
    assert!(matches!(duplicate, Err(Error::Duplicate)));

    service
        .review(alice, manager.id, good_review())
        .await
        .unwrap();
    let other = NewReview {
        pays_on_time: 4,
        months: 10,
        late_months: 0,
        ..good_review()
    };
    let rolled = service.review(bob, manager.id, other).await.unwrap();
    assert_eq!(rolled.reviews, 2);
    assert_eq!(rolled.ratings.pays_on_time, 3.0);
    assert_eq!((rolled.months, rolled.late_months), (24, 5));
    assert!(rolled.mine.is_some());

    let after = service.delete_review(bob, manager.id).await.unwrap();
    assert_eq!(after.reviews, 1);
    assert!(after.mine.is_none());
}

type Mutation = (&'static str, fn(&mut NewReview));

#[tokio::test]
async fn review_validation() {
    let cases: [Mutation; 5] = [
        ("rating 0", |r| r.pays_on_time = 0),
        ("rating 6", |r| r.good_tenants = 6),
        ("no doors", |r| r.doors = 0),
        ("late over months", |r| r.late_months = r.months + 1),
        ("long body", |r| r.body = "a".repeat(601)),
    ];
    for (name, mutate) in cases {
        let (service, _, _) = test_service();
        let mut review = good_review();
        mutate(&mut review);
        let result = service.review(Uuid::new_v4(), Uuid::new_v4(), review).await;
        assert!(matches!(result, Err(Error::Invalid(_))), "{name}");
    }
}

#[tokio::test]
async fn report_price_validation() {
    let (service, store, _) = test_service();
    let actor = Uuid::new_v4();
    service
        .report_price(actor, "85204", "plumber-visit", 189, "2026-11-02")
        .await
        .unwrap();
    {
        let memory = store.0.lock().unwrap();
        assert_eq!(memory.reports.len(), 1);
        assert_eq!(memory.reports[0].amount, 189);
    }
    for (zip, kind, amount, paid_on) in [
        ("8520", "plumber-visit", 1, "2026-11-02"),
        ("85204", "astrologer", 1, "2026-11-02"),
        ("85204", "rekey", 1, "2026-12-01"),
        ("85204", "rekey", 1, "2023-01-01"),
        ("85204", "rekey", 1, "11/02/2026"),
        ("85204", "rekey", 1, "2026-1-2"),
        ("85204", "rekey", 1, "2024-11-15"),
        ("85204", "rekey", -1, "2026-11-02"),
    ] {
        let result = service
            .report_price(actor, zip, kind, amount, paid_on)
            .await;
        assert!(matches!(result, Err(Error::Invalid(_))), "{paid_on} {kind}");
    }
}

#[tokio::test]
async fn prices_follow_service_order() {
    let (service, store, _) = test_service();
    store.0.lock().unwrap().lines = ["rekey", "tenant-screening", "plumber-visit"]
        .map(|id| PriceLine {
            service: id.into(),
            ..PriceLine::default()
        })
        .to_vec();
    let lines = service.prices("85204").await.unwrap();
    let order: Vec<&str> = lines.iter().map(|line| line.service.as_str()).collect();
    assert_eq!(order, ["tenant-screening", "plumber-visit", "rekey"]);
    assert!(matches!(
        service.prices("abc").await,
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn shared_deal_lifecycle() {
    let (service, _, now) = test_service();
    let input = NewSharedDeal {
        sender_name: "Dana".into(),
        phone: "(602) 555-0142".into(),
        statement: "This house would cost us about $196 a month.".into(),
        breakdown: vec![
            line("Rent coming in", "$2,450"),
            line("Loan, tax, insurance", "$2,277"),
        ],
        image: "/design/homes/mesa-ranch.svg".into(),
        ..NewSharedDeal::default()
    };
    let deal = service.share_deal(Uuid::new_v4(), input).await.unwrap();
    assert_eq!(deal.token.len(), 22);
    assert_eq!(deal.phone, "6025550142");
    assert_eq!(deal.expires_at, *now.lock().unwrap() + shared_deal_ttl());
    let found = service.shared_deal(&deal.token).await.unwrap();
    assert_eq!(found.sender_name, "Dana");
    assert!(matches!(
        service.shared_deal("short").await,
        Err(Error::NotFound)
    ));
    let stranger = service.unshare_deal(Uuid::new_v4(), &deal.token).await;
    assert!(matches!(stranger, Err(Error::NotFound)));

    *now.lock().unwrap() += shared_deal_ttl();
    assert!(matches!(
        service.shared_deal(&deal.token).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn share_deal_validation() {
    let named = || NewSharedDeal {
        sender_name: "Dana".into(),
        statement: "x".into(),
        ..NewSharedDeal::default()
    };
    let cases = [
        (
            "no name",
            NewSharedDeal {
                sender_name: String::new(),
                ..named()
            },
        ),
        (
            "no statement",
            NewSharedDeal {
                statement: String::new(),
                ..named()
            },
        ),
        (
            "bad phone",
            NewSharedDeal {
                phone: "call me".into(),
                ..named()
            },
        ),
        (
            "bad image",
            NewSharedDeal {
                image: "javascript:alert(1)".into(),
                ..named()
            },
        ),
        (
            "too many rows",
            NewSharedDeal {
                breakdown: vec![Line::default(); 7],
                ..named()
            },
        ),
        (
            "empty row",
            NewSharedDeal {
                breakdown: vec![Line::default()],
                ..named()
            },
        ),
    ];
    for (name, input) in cases {
        let (service, _, _) = test_service();
        let result = service.share_deal(Uuid::new_v4(), input).await;
        assert!(matches!(result, Err(Error::Invalid(_))), "{name}");
    }
}

fn app(service: Arc<Service>) -> Router {
    let handler = Arc::new(HttpHandler::new(service));
    public_routes(handler.clone())
        .merge(optional_routes(handler.clone()))
        .merge(routes(handler))
}

async fn send(
    app: &Router,
    actor: Option<Uuid>,
    method: Method,
    uri: &str,
    body: &str,
) -> (StatusCode, HeaderMap, String) {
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
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, headers, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn http_routes() {
    let (service, _, _) = test_service();
    let app = app(service);
    let actor = Some(Uuid::new_v4());

    let body = r#"{"sender_name":"Dana","statement":"About $196 a month.","breakdown":[{"label":"Rent","value":"$2,450"}]}"#;
    let (status, _, text) = send(&app, actor, Method::POST, "/api/v1/shared-deals", body).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let created: Value = serde_json::from_str(&text).unwrap();
    let token = created["token"].as_str().unwrap();
    assert_eq!(created["path"], format!("/share/{token}"));

    let uri = format!("/api/v1/shared-deals/{token}");
    let (status, headers, text) = send(&app, None, Method::GET, &uri, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "private, no-store");
    assert_eq!(headers["x-robots-tag"], "noindex");
    assert_eq!(headers["content-type"], "application/json");
    let found: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        found["deal"]["breakdown"],
        json!([{"label": "Rent", "value": "$2,450"}])
    );
    assert_eq!(found["deal"]["expires_at"], "2026-12-15T12:00:00Z");

    let (status, _, _) = send(&app, None, Method::GET, "/api/v1/managers?market=NYC", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = send(&app, None, Method::POST, "/api/v1/prices", "{}").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let nested = r#"{"sender_name":"Dana","statement":"x","breakdown":[["Rent","1"]]}"#;
    let (status, _, text) = send(&app, actor, Method::POST, "/api/v1/shared-deals", nested).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(text, "{\"error\":\"invalid JSON request\"}\n");
}

#[tokio::test]
async fn http_price_reads_are_cached_and_shaped_like_go() {
    let (service, store, _) = test_service();
    {
        let mut memory = store.0.lock().unwrap();
        memory.zips = vec![ZipSummary {
            zip: "85204".into(),
            services: 1,
        }];
        memory.lines = vec![PriceLine {
            service: "rekey".into(),
            median: 90,
            low: 70,
            high: 120,
            reports: 3,
            latest: NaiveDate::from_ymd_opt(2026, 11, 2),
        }];
    }
    let app = app(service);

    let (_, headers, text) = send(&app, None, Method::GET, "/api/v1/prices/85204", "").await;
    assert_eq!(headers["cache-control"], "public, max-age=300");
    assert_eq!(
        text,
        "{\"as_of\":\"2026-11-02\",\"min_reports\":3,\"prices\":[{\"service\":\"rekey\",\"label\":\"Rekey\",\"median\":90,\"low\":70,\"high\":120,\"reports\":3}],\"zip\":\"85204\"}\n"
    );

    let (_, headers, text) = send(&app, None, Method::GET, "/api/v1/prices", "").await;
    assert_eq!(headers["cache-control"], "public, max-age=300");
    assert!(text.starts_with("{\"min_reports\":3,\"services\":[{\"id\":\"tenant-screening\""));
    assert!(text.ends_with("\"zips\":[{\"zip\":\"85204\",\"services\":1}]}\n"));
}

#[tokio::test]
async fn http_ratings_encode_whole_numbers_without_a_fraction() {
    let (service, _, _) = test_service();
    let alice = Uuid::new_v4();
    let manager = service
        .add_manager(alice, manager_input("PHX", "Desert Key"))
        .await
        .unwrap();
    service
        .review(alice, manager.id, good_review())
        .await
        .unwrap();
    let (_, _, text) = send(
        &app(service),
        None,
        Method::GET,
        "/api/v1/managers?market=phx",
        "",
    )
    .await;
    assert!(text.contains("\"overall\":2.5,\"ratings\":{\"pays_on_time\":2,"));
    assert!(text.contains("\"featured\":null,\"mine\":null"));
}

#[tokio::test]
async fn delete_price_report_owner_only() {
    let (service, store, _) = test_service();
    let owner = Uuid::new_v4();
    let id = service
        .report_price(owner, "85204", "plumber-visit", 189, "2026-11-02")
        .await
        .unwrap();
    assert_eq!(store.0.lock().unwrap().reports[0].id, id);

    for (name, actor, target) in [
        ("another member's report", Uuid::new_v4(), id.to_string()),
        ("unknown report", owner, Uuid::new_v4().to_string()),
        ("malformed id", owner, "not-a-uuid".to_string()),
        ("empty id", owner, String::new()),
    ] {
        let result = service.delete_price_report(actor, &target).await;
        assert!(matches!(result, Err(Error::NotFound)), "{name}");
        assert_eq!(store.0.lock().unwrap().reports.len(), 1, "{name}");
    }

    service
        .delete_price_report(owner, &id.to_string())
        .await
        .unwrap();
    assert!(store.0.lock().unwrap().reports.is_empty());
    let again = service.delete_price_report(owner, &id.to_string()).await;
    assert!(matches!(again, Err(Error::NotFound)));
}

#[tokio::test]
async fn delete_price_report_route() {
    let (service, store, _) = test_service();
    let app = app(service);
    let owner = Some(Uuid::new_v4());

    let body = r#"{"zip":"85204","service":"rekey","amount":90,"paid_on":"2026-11-02"}"#;
    let (status, headers, _) = send(&app, owner, Method::POST, "/api/v1/prices", body).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let location = headers["location"].to_str().unwrap().to_string();
    let id = store.0.lock().unwrap().reports[0].id;
    assert_eq!(location, format!("/api/v1/prices/reports/{id}"));

    let (status, _, _) = send(&app, None, Method::DELETE, &location, "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let other = Some(Uuid::new_v4());
    let (status, headers, _) = send(&app, other, Method::DELETE, &location, "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(store.0.lock().unwrap().reports.len(), 1);
    let (status, _, _) = send(&app, owner, Method::DELETE, &location, "").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(store.0.lock().unwrap().reports.is_empty());
}
