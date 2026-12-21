use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use chrono::NaiveDate;
use rt_core::accounts::Viewer;
use rt_core::web;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::http::{ad_error, decode, found, no_store, parse_ad_id, query_value, require_user};
use crate::application::ReviewerCheck;
use crate::application::house::HouseAdService;
use crate::domain::house::{HouseAd, HouseAdInput, HouseReport, Placement};
use crate::domain::{AdError, EventKind};

const DEFAULT_WINDOW_DAYS: u64 = 30;

pub struct HouseAdHandler {
    ads: HouseAdService,
    editors: Arc<dyn ReviewerCheck>,
}

impl HouseAdHandler {
    pub fn new(ads: HouseAdService, editors: Arc<dyn ReviewerCheck>) -> Self {
        Self { ads, editors }
    }

    async fn require_editor(&self, viewer: &Viewer) -> Result<Uuid, Response> {
        let actor = require_user(viewer)?;
        if self.editors.allowed(viewer).await {
            return Ok(actor);
        }
        Err(web::error(StatusCode::FORBIDDEN, "editor access required"))
    }
}

pub fn house_public_routes(handler: Arc<HouseAdHandler>) -> Router {
    Router::new()
        .route("/api/v1/house-ads", get(live))
        .route("/api/v1/house-ads/{id}/view", post(view))
        .route("/api/v1/house-ads/{id}/click", get(click))
        .with_state(handler)
}

pub fn house_routes(handler: Arc<HouseAdHandler>) -> Router {
    Router::new()
        .route("/api/v1/review/house-ads", get(report).post(create))
        .route("/api/v1/review/house-ads/{id}", put(edit))
        .route("/api/v1/review/house-ads/{id}/status", put(set_status))
        .with_state(handler)
}

#[derive(Serialize)]
struct LiveAdView {
    id: Uuid,
    sponsor: String,
    headline: String,
    body: String,
    cta: String,
    image: String,
    click_path: String,
}

#[derive(Serialize)]
struct LiveResponse {
    ad: Option<LiveAdView>,
}

#[derive(Serialize)]
struct HouseAdView {
    id: Uuid,
    sponsor: String,
    headline: String,
    body: String,
    cta: String,
    url: String,
    image: String,
    placements: Vec<&'static str>,
    status: &'static str,
    created_at: String,
    views: i64,
    clicks: i64,
}

#[derive(Serialize)]
struct DayView {
    day: NaiveDate,
    views: i64,
    clicks: i64,
}

#[derive(Serialize)]
struct ReportResponse {
    window_days: u64,
    ads: Vec<HouseAdView>,
    days: Vec<DayView>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct HouseAdRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    sponsor: String,
    #[serde(deserialize_with = "web::null_as_default")]
    headline: String,
    #[serde(deserialize_with = "web::null_as_default")]
    body: String,
    #[serde(deserialize_with = "web::null_as_default")]
    cta: String,
    #[serde(deserialize_with = "web::null_as_default")]
    url: String,
    #[serde(deserialize_with = "web::null_as_default")]
    image: String,
    #[serde(deserialize_with = "web::null_as_default")]
    placements: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct StatusRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    status: String,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ViewRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    placement: String,
}

impl From<HouseAdRequest> for HouseAdInput {
    fn from(request: HouseAdRequest) -> Self {
        Self {
            sponsor: request.sponsor,
            headline: request.headline,
            body: request.body,
            cta: request.cta,
            url: request.url,
            image: request.image,
            placements: request.placements,
        }
    }
}

impl From<HouseAd> for HouseAdView {
    fn from(ad: HouseAd) -> Self {
        Self {
            id: ad.id,
            sponsor: ad.content.sponsor,
            headline: ad.content.headline,
            body: ad.content.body,
            cta: ad.content.cta,
            url: ad.content.url,
            image: ad.content.image,
            placements: ad
                .content
                .placements
                .iter()
                .map(|placement| placement.as_str())
                .collect(),
            status: ad.status.as_str(),
            created_at: web::format_time(&ad.created_at),
            views: ad.views,
            clicks: ad.clicks,
        }
    }
}

impl From<HouseReport> for ReportResponse {
    fn from(report: HouseReport) -> Self {
        Self {
            window_days: report.window_days,
            ads: report.ads.into_iter().map(HouseAdView::from).collect(),
            days: report
                .days
                .into_iter()
                .map(|stats| DayView {
                    day: stats.day,
                    views: stats.views,
                    clicks: stats.clicks,
                })
                .collect(),
        }
    }
}

fn house_error(action: &str, error: AdError) -> Response {
    match error {
        AdError::TooManyAds => web::error(
            StatusCode::CONFLICT,
            "you have reached the limit of ads; edit a paused one instead",
        ),
        other => ad_error(action, other),
    }
}

async fn live(State(handler): State<Arc<HouseAdHandler>>, RawQuery(query): RawQuery) -> Response {
    let requested = query_value(query.as_deref(), "placement");
    let placement = match Placement::parse(&requested) {
        Ok(placement) => placement,
        Err(error) => return house_error("serve house ad", error),
    };
    match handler.ads.live(placement).await {
        Ok(ad) => no_store(web::json(
            StatusCode::OK,
            &LiveResponse {
                ad: ad.map(|ad| LiveAdView {
                    id: ad.id,
                    click_path: format!(
                        "/api/v1/house-ads/{}/click?placement={}",
                        ad.id,
                        placement.as_str()
                    ),
                    sponsor: ad.content.sponsor,
                    headline: ad.content.headline,
                    body: ad.content.body,
                    cta: ad.content.cta,
                    image: ad.content.image,
                }),
            },
        )),
        Err(error) => house_error("serve house ad", error),
    }
}

async fn view(
    State(handler): State<Arc<HouseAdHandler>>,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let ad_id = match parse_ad_id(&id) {
        Ok(ad_id) => ad_id,
        Err(response) => return response,
    };
    let request: ViewRequest = match decode(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    match handler
        .ads
        .record(ad_id, &request.placement, EventKind::Impression)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => house_error("record house ad view", error),
    }
}

async fn click(
    State(handler): State<Arc<HouseAdHandler>>,
    method: Method,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let ad_id = match parse_ad_id(&id) {
        Ok(ad_id) => ad_id,
        Err(response) => return response,
    };
    if method == Method::GET {
        let placement = query_value(query.as_deref(), "placement");
        if let Err(error) = handler
            .ads
            .record(ad_id, &placement, EventKind::Click)
            .await
        {
            tracing::warn!(error = %error, "record house ad click");
        }
    }
    match handler.ads.destination(ad_id).await {
        Ok(target) => found(&method, &target),
        Err(error) => house_error("open house ad", error),
    }
}

async fn report(
    State(handler): State<Arc<HouseAdHandler>>,
    viewer: Viewer,
    RawQuery(query): RawQuery,
) -> Response {
    let actor = match handler.require_editor(&viewer).await {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let requested = query_value(query.as_deref(), "days");
    let window_days = if requested.is_empty() {
        DEFAULT_WINDOW_DAYS
    } else {
        requested.parse().unwrap_or_default()
    };
    match handler.ads.report(actor, window_days).await {
        Ok(report) => no_store(web::json(StatusCode::OK, &ReportResponse::from(report))),
        Err(error) => house_error("report house ads", error),
    }
}

async fn create(
    State(handler): State<Arc<HouseAdHandler>>,
    viewer: Viewer,
    body: Body,
) -> Response {
    let actor = match handler.require_editor(&viewer).await {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: HouseAdRequest = match decode(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    match handler.ads.create(actor, &request.into()).await {
        Ok(ad) => web::json(StatusCode::CREATED, &HouseAdView::from(ad)),
        Err(error) => house_error("create house ad", error),
    }
}

async fn edit(
    State(handler): State<Arc<HouseAdHandler>>,
    viewer: Viewer,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let actor = match handler.require_editor(&viewer).await {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let ad_id = match parse_ad_id(&id) {
        Ok(ad_id) => ad_id,
        Err(response) => return response,
    };
    let request: HouseAdRequest = match decode(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    match handler.ads.edit(actor, ad_id, &request.into()).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => house_error("edit house ad", error),
    }
}

async fn set_status(
    State(handler): State<Arc<HouseAdHandler>>,
    viewer: Viewer,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let actor = match handler.require_editor(&viewer).await {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let ad_id = match parse_ad_id(&id) {
        Ok(ad_id) => ad_id,
        Err(response) => return response,
    };
    let request: StatusRequest = match decode(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    match handler.ads.set_status(actor, ad_id, &request.status).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => house_error("change house ad status", error),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use axum::body::to_bytes;
    use axum::http::Request;
    use chrono::{DateTime, Utc};
    use rt_core::accounts::Identity;
    use tower::ServiceExt;

    use super::*;
    use crate::application::house::HouseStore;
    use crate::domain::house::{DayStats, HouseAdContent, HouseStatus};

    #[derive(Default)]
    struct Stub {
        live: Option<HouseAd>,
        events: Mutex<Vec<(Placement, EventKind)>>,
        writes: Mutex<Vec<&'static str>>,
    }

    impl Stub {
        fn wrote(&self, action: &'static str) -> Result<bool, AdError> {
            self.writes.lock().unwrap().push(action);
            Ok(true)
        }
    }

    #[async_trait]
    impl HouseStore for Stub {
        async fn ads(&self, _: Uuid, _: NaiveDate) -> Result<Vec<HouseAd>, AdError> {
            Ok(vec![])
        }
        async fn days(&self, _: Uuid, _: NaiveDate) -> Result<Vec<DayStats>, AdError> {
            Ok(vec![])
        }
        async fn create(&self, _: Uuid, ad: &HouseAd) -> Result<bool, AdError> {
            assert_eq!(ad.status, HouseStatus::Paused);
            self.wrote("create")
        }
        async fn edit(
            &self,
            _: Uuid,
            _: Uuid,
            _: &HouseAdContent,
            _: DateTime<Utc>,
        ) -> Result<bool, AdError> {
            self.wrote("edit")
        }
        async fn set_status(
            &self,
            _: Uuid,
            _: Uuid,
            _: HouseStatus,
            _: DateTime<Utc>,
        ) -> Result<bool, AdError> {
            self.wrote("status")
        }
        async fn live_ad(&self, _: Placement) -> Result<Option<HouseAd>, AdError> {
            Ok(self.live.clone())
        }
        async fn record(
            &self,
            _: Uuid,
            _: Uuid,
            placement: Placement,
            kind: EventKind,
            _: DateTime<Utc>,
        ) -> Result<bool, AdError> {
            self.events.lock().unwrap().push((placement, kind));
            Ok(self.live.is_some())
        }
        async fn url(&self, _: Uuid) -> Result<Option<String>, AdError> {
            Ok(self.live.as_ref().map(|ad| ad.content.url.clone()))
        }
    }

    struct Editors(bool);

    #[async_trait]
    impl ReviewerCheck for Editors {
        async fn allowed(&self, _: &Viewer) -> bool {
            self.0
        }
    }

    const GOOD_AD: &str = r#"{"sponsor":"Better Guests","headline":"h","body":"b","cta":"c","url":"https://example.com","image":"/ads/a.webp","placements":["feed"]}"#;

    fn live_stub() -> Arc<Stub> {
        Arc::new(Stub {
            live: Some(HouseAd {
                id: Uuid::nil(),
                content: HouseAdContent {
                    sponsor: "Better Guests".into(),
                    headline: "h".into(),
                    body: "b".into(),
                    cta: "c".into(),
                    url: "https://example.com/hidden".into(),
                    image: "/ads/a.webp".into(),
                    placements: vec![Placement::Feed],
                },
                status: HouseStatus::Active,
                created_at: DateTime::default(),
                views: 0,
                clicks: 0,
            }),
            ..Default::default()
        })
    }

    async fn call(
        stub: &Arc<Stub>,
        editor: Option<bool>,
        method: &str,
        path: &str,
        body: &str,
    ) -> (StatusCode, String) {
        let handler = Arc::new(HouseAdHandler::new(
            HouseAdService::new(stub.clone()),
            Arc::new(Editors(editor.unwrap_or_default())),
        ));
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::from(body.to_string()))
            .unwrap();
        if editor.is_some() {
            request.extensions_mut().insert(Identity {
                user_id: Uuid::new_v4(),
                clerk_user_id: "user_1".into(),
            });
        }
        let response = house_public_routes(handler.clone())
            .merge(house_routes(handler))
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 1 << 16).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn only_editors_reach_the_admin_routes() {
        let one = format!("/api/v1/review/house-ads/{}", Uuid::nil());
        let status = format!("{one}/status");
        let stub = live_stub();
        for (method, path, body, success) in [
            ("GET", "/api/v1/review/house-ads", "", StatusCode::OK),
            (
                "POST",
                "/api/v1/review/house-ads",
                GOOD_AD,
                StatusCode::CREATED,
            ),
            ("PUT", one.as_str(), GOOD_AD, StatusCode::NO_CONTENT),
            (
                "PUT",
                status.as_str(),
                r#"{"status":"active"}"#,
                StatusCode::NO_CONTENT,
            ),
        ] {
            stub.writes.lock().unwrap().clear();
            let signed_out = call(&stub, None, method, path, body).await.0;
            assert_eq!(signed_out, StatusCode::UNAUTHORIZED, "{method} {path}");
            let member = call(&stub, Some(false), method, path, body).await.0;
            assert_eq!(member, StatusCode::FORBIDDEN, "{method} {path}");
            assert!(stub.writes.lock().unwrap().is_empty(), "{method} {path}");
            let editor = call(&stub, Some(true), method, path, body).await.0;
            assert_eq!(editor, success, "{method} {path}");
        }
    }

    #[tokio::test]
    async fn serving_counts_nothing_and_hides_the_link() {
        let stub = live_stub();
        let (status, body) = call(&stub, None, "GET", "/api/v1/house-ads?placement=feed", "").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("/click?placement=feed"), "{body}");
        assert!(!body.contains("hidden"), "{body}");
        assert!(stub.events.lock().unwrap().is_empty());
        let unknown = call(&stub, None, "GET", "/api/v1/house-ads?placement=x", "").await;
        assert_eq!(unknown.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn views_and_clicks_are_counted_once_each() {
        let stub = live_stub();
        let base = format!("/api/v1/house-ads/{}", Uuid::nil());
        let click = format!("{base}/click?placement=short_term");
        let view = call(
            &stub,
            None,
            "POST",
            &format!("{base}/view"),
            r#"{"placement":"feed"}"#,
        )
        .await;
        assert_eq!(view.0, StatusCode::NO_CONTENT);
        assert_eq!(
            call(&stub, None, "HEAD", &click, "").await.0,
            StatusCode::FOUND
        );
        assert_eq!(
            call(&stub, None, "GET", &click, "").await.0,
            StatusCode::FOUND
        );
        assert_eq!(
            *stub.events.lock().unwrap(),
            [
                (Placement::Feed, EventKind::Impression),
                (Placement::ShortTerm, EventKind::Click)
            ]
        );
        let uncounted = format!("{base}/click?placement=unknown");
        assert_eq!(
            call(&stub, None, "GET", &uncounted, "").await.0,
            StatusCode::FOUND
        );
        assert_eq!(stub.events.lock().unwrap().len(), 2);
        let missing = call(&Arc::default(), None, "GET", &click, "").await;
        assert_eq!(missing.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_report_covers_the_chosen_window() {
        let (_, body) = call(
            &Arc::default(),
            Some(true),
            "GET",
            "/api/v1/review/house-ads?days=7",
            "",
        )
        .await;
        assert!(body.starts_with(r#"{"window_days":7,"ads":[],"#), "{body}");
        assert_eq!(body.matches("\"day\"").count(), 7);
        let odd = call(
            &Arc::default(),
            Some(true),
            "GET",
            "/api/v1/review/house-ads?days=8",
            "",
        )
        .await;
        assert_eq!(odd.0, StatusCode::BAD_REQUEST);
    }
}
