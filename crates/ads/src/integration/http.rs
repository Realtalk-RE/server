use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use chrono::SecondsFormat;
use rt_core::accounts::Viewer;
use rt_core::web;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::application::{ReviewerCheck, UseCases};
use crate::domain::{
    Ad, AdError, NewAd, PRICE_CENTS_PER_VIEW, TOP_UP_AMOUNTS_CENTS, Topic, host_of,
};

const MAX_REQUEST_BYTES: usize = 8 << 10;
const INVALID_JSON: &str = "invalid JSON request";
const ONE_OBJECT: &str = "request body must contain one JSON object";

pub type ReturnOrigin = Arc<dyn Fn(&HeaderMap) -> String + Send + Sync>;

pub struct HttpHandler {
    ads: Arc<dyn UseCases>,
    reviewers: Arc<dyn ReviewerCheck>,
    return_origin: ReturnOrigin,
}

impl HttpHandler {
    pub fn new(
        ads: Arc<dyn UseCases>,
        reviewers: Arc<dyn ReviewerCheck>,
        return_origin: ReturnOrigin,
    ) -> Self {
        Self {
            ads,
            reviewers,
            return_origin,
        }
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/ads", get(serve))
        .route("/api/v1/ads/{id}/click", get(click))
        .with_state(handler)
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/me/ads", get(mine).post(create))
        .route("/api/v1/me/ads/{id}/status", put(change_status))
        .route("/api/v1/me/ads/top-ups", post(top_up))
        .route("/api/v1/review/ads", get(review_queue))
        .route("/api/v1/review/ads/{id}", patch(review))
        .with_state(handler)
}

#[derive(Serialize)]
struct ServedAdView<'a> {
    id: Uuid,
    headline: &'a str,
    body: &'a str,
    cta: &'a str,
    host: String,
    click_path: String,
}

#[derive(Serialize)]
struct ServedResponse<'a> {
    ad: Option<ServedAdView<'a>>,
}

#[derive(Serialize)]
struct AdView {
    id: Uuid,
    headline: String,
    body: String,
    cta: String,
    url: String,
    topic: &'static str,
    status: &'static str,
    created_at: String,
    views: i64,
    clicks: i64,
    spent_cents: i64,
}

impl From<Ad> for AdView {
    fn from(ad: Ad) -> Self {
        let spent_cents = ad.spent_cents();
        Self {
            id: ad.id,
            headline: ad.headline,
            body: ad.body,
            cta: ad.cta,
            url: ad.url,
            topic: ad.topic.as_str(),
            status: ad.status.as_str(),
            created_at: ad.created_at.to_rfc3339_opts(SecondsFormat::Secs, true),
            views: ad.views,
            clicks: ad.clicks,
            spent_cents,
        }
    }
}

#[derive(Serialize)]
struct DashboardResponse {
    ads: Vec<AdView>,
    balance_cents: i64,
    price_cents_per_view: i64,
    top_up_amounts: [i64; 4],
}

#[derive(Serialize)]
struct QueueResponse {
    ads: Vec<AdView>,
}

#[derive(Serialize)]
struct UrlResponse {
    url: String,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CreateAdRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    headline: String,
    #[serde(deserialize_with = "web::null_as_default")]
    body: String,
    #[serde(deserialize_with = "web::null_as_default")]
    cta: String,
    #[serde(deserialize_with = "web::null_as_default")]
    url: String,
    #[serde(deserialize_with = "web::null_as_default")]
    topic: String,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct StatusRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    status: String,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TopUpRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    amount_cents: i64,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ReviewRequest {
    #[serde(deserialize_with = "web::null_as_default")]
    decision: String,
}

fn parse_request<T: DeserializeOwned + Default>(body: &[u8]) -> Result<T, &'static str> {
    let mut decoder = serde_json::Deserializer::from_slice(body);
    let value = Value::deserialize(&mut decoder).map_err(|_| INVALID_JSON)?;
    let request = match value {
        Value::Null => T::default(),
        Value::Object(_) => serde_json::from_value(value).map_err(|_| INVALID_JSON)?,
        _ => return Err(INVALID_JSON),
    };
    decoder.end().map_err(|_| ONE_OBJECT)?;
    Ok(request)
}

pub(super) async fn decode<T: DeserializeOwned + Default>(body: Body) -> Result<T, Response> {
    let parsed = match web::read_body(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => parse_request(&bytes),
        Err(_) => Err(INVALID_JSON),
    };
    parsed.map_err(|message| web::error(StatusCode::BAD_REQUEST, message))
}

pub(super) fn require_user(viewer: &Viewer) -> Result<Uuid, Response> {
    viewer
        .user_id()
        .ok_or_else(|| web::error(StatusCode::UNAUTHORIZED, "authentication required"))
}

async fn require_reviewer(handler: &HttpHandler, viewer: &Viewer) -> Result<Uuid, Response> {
    let actor = require_user(viewer)?;
    if !handler.reviewers.allowed(viewer).await {
        return Err(web::error(
            StatusCode::FORBIDDEN,
            "reviewer access required",
        ));
    }
    Ok(actor)
}

fn not_found() -> Response {
    web::error(StatusCode::NOT_FOUND, "ad not found")
}

pub(super) fn parse_ad_id(raw: &str) -> Result<Uuid, Response> {
    Uuid::parse_str(raw).map_err(|_| not_found())
}

pub(super) fn ad_error(action: &str, error: AdError) -> Response {
    match error {
        AdError::InvalidAd(_)
        | AdError::InvalidTopUp(_)
        | AdError::InvalidTopic(_)
        | AdError::InvalidStatus(_) => web::error(StatusCode::BAD_REQUEST, &error.to_string()),
        AdError::NotFound => not_found(),
        AdError::TooManyAds => web::error(
            StatusCode::CONFLICT,
            "you have reached the limit of ads for one account",
        ),
        AdError::Other(error) => {
            tracing::error!(error = %error, "{action}");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

pub(super) fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(super) fn query_value(query: Option<&str>, name: &str) -> String {
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

async fn serve(State(handler): State<Arc<HttpHandler>>, RawQuery(query): RawQuery) -> Response {
    let topic = match Topic::parse(&query_value(query.as_deref(), "topic")) {
        Ok(topic) => topic,
        Err(error) => return ad_error("serve ad", error),
    };
    let ad = match handler.ads.serve(topic).await {
        Ok(ad) => ad,
        Err(error) => return ad_error("serve ad", error),
    };
    let view = ad.as_ref().map(|ad| ServedAdView {
        id: ad.id,
        headline: &ad.headline,
        body: &ad.body,
        cta: &ad.cta,
        host: host_of(&ad.url),
        click_path: format!("/api/v1/ads/{}/click", ad.id),
    });
    no_store(web::json(StatusCode::OK, &ServedResponse { ad: view }))
}

fn escape_non_ascii(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii() {
            escaped.push(char::from(byte));
        } else {
            escaped.push_str(&format!("%{byte:x}"));
        }
    }
    escaped
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&#34;")
        .replace('\'', "&#39;")
}

pub(super) fn found(method: &Method, target: &str) -> Response {
    let location = match HeaderValue::from_str(&escape_non_ascii(target)) {
        Ok(location) => location,
        Err(error) => {
            tracing::error!(error = %error, "click ad");
            return web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong");
        }
    };
    let body = if method == Method::GET {
        format!("<a href=\"{}\">Found</a>.\n\n", escape_html(target))
    } else {
        String::new()
    };
    let mut response = (
        StatusCode::FOUND,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response();
    response.headers_mut().insert(header::LOCATION, location);
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    no_store(response)
}

async fn click(
    State(handler): State<Arc<HttpHandler>>,
    method: Method,
    Path(id): Path<String>,
) -> Response {
    let ad_id = match parse_ad_id(&id) {
        Ok(ad_id) => ad_id,
        Err(response) => return response,
    };
    match handler.ads.click(ad_id).await {
        Ok(target) => found(&method, &target),
        Err(error) => ad_error("click ad", error),
    }
}

async fn mine(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let account_id = match require_user(&viewer) {
        Ok(account_id) => account_id,
        Err(response) => return response,
    };
    match handler.ads.dashboard(account_id).await {
        Ok(dashboard) => web::json(
            StatusCode::OK,
            &DashboardResponse {
                ads: dashboard.ads.into_iter().map(AdView::from).collect(),
                balance_cents: dashboard.balance_cents,
                price_cents_per_view: PRICE_CENTS_PER_VIEW,
                top_up_amounts: TOP_UP_AMOUNTS_CENTS,
            },
        ),
        Err(error) => ad_error("load ad dashboard", error),
    }
}

async fn create(State(handler): State<Arc<HttpHandler>>, viewer: Viewer, body: Body) -> Response {
    let account_id = match require_user(&viewer) {
        Ok(account_id) => account_id,
        Err(response) => return response,
    };
    let request: CreateAdRequest = match decode(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let input = NewAd {
        headline: request.headline,
        body: request.body,
        cta: request.cta,
        url: request.url,
        topic: request.topic,
    };
    match handler.ads.create_ad(account_id, input).await {
        Ok(ad) => web::json(StatusCode::CREATED, &AdView::from(ad)),
        Err(error) => ad_error("create ad", error),
    }
}

async fn change_status(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let account_id = match require_user(&viewer) {
        Ok(account_id) => account_id,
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
    match handler
        .ads
        .change_status(account_id, ad_id, &request.status)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => ad_error("change ad status", error),
    }
}

async fn top_up(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let account_id = match require_user(&viewer) {
        Ok(account_id) => account_id,
        Err(response) => return response,
    };
    let request: TopUpRequest = match decode(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let return_base_url = (handler.return_origin)(&headers);
    match handler
        .ads
        .start_top_up(account_id, request.amount_cents, &return_base_url)
        .await
    {
        Ok(url) => web::json(StatusCode::OK, &UrlResponse { url }),
        Err(error) => ad_error("start ad top-up", error),
    }
}

async fn review_queue(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let actor = match require_reviewer(&handler, &viewer).await {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    match handler.ads.pending(actor).await {
        Ok(pending) => web::json(
            StatusCode::OK,
            &QueueResponse {
                ads: pending.into_iter().map(AdView::from).collect(),
            },
        ),
        Err(error) => ad_error("list pending ads", error),
    }
}

async fn review(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    let actor = match require_reviewer(&handler, &viewer).await {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let ad_id = match parse_ad_id(&id) {
        Ok(ad_id) => ad_id,
        Err(response) => return response,
    };
    let request: ReviewRequest = match decode(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    match handler.ads.review(actor, ad_id, &request.decision).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => ad_error("review ad", error),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use axum::body::to_bytes;
    use axum::http::Request;
    use chrono::{TimeZone, Utc};
    use rt_core::accounts::Identity;
    use tower::ServiceExt;

    use super::*;
    use crate::domain::{AdStatus, Dashboard};

    #[derive(Default)]
    struct StubCases {
        served: Option<Ad>,
        click_target: Option<String>,
        reviewed: Mutex<Vec<String>>,
        top_ups: Mutex<Vec<(i64, String)>>,
        created: Mutex<usize>,
    }

    fn ad(url: &str) -> Ad {
        Ad {
            id: Uuid::new_v4(),
            account_id: Uuid::new_v4(),
            headline: "Hello".into(),
            body: "b".into(),
            cta: "c".into(),
            url: url.into(),
            topic: Topic::News,
            status: AdStatus::Pending,
            created_at: Utc.with_ymd_and_hms(2026, 12, 3, 12, 0, 0).unwrap(),
            views: 3,
            clicks: 1,
        }
    }

    #[async_trait]
    impl UseCases for StubCases {
        async fn create_ad(&self, _: Uuid, _: NewAd) -> Result<Ad, AdError> {
            *self.created.lock().unwrap() += 1;
            Ok(ad("https://example.com"))
        }

        async fn dashboard(&self, _: Uuid) -> Result<Dashboard, AdError> {
            Ok(Dashboard {
                ads: vec![],
                balance_cents: 5000,
            })
        }

        async fn change_status(&self, _: Uuid, _: Uuid, _: &str) -> Result<(), AdError> {
            Ok(())
        }

        async fn start_top_up(
            &self,
            _: Uuid,
            amount_cents: i64,
            return_base_url: &str,
        ) -> Result<String, AdError> {
            self.top_ups
                .lock()
                .unwrap()
                .push((amount_cents, return_base_url.into()));
            Ok("https://checkout.stripe.test/session".into())
        }

        async fn pending(&self, _: Uuid) -> Result<Vec<Ad>, AdError> {
            Ok(vec![])
        }

        async fn review(&self, _: Uuid, _: Uuid, decision: &str) -> Result<(), AdError> {
            self.reviewed.lock().unwrap().push(decision.into());
            Ok(())
        }

        async fn serve(&self, _: Topic) -> Result<Option<Ad>, AdError> {
            Ok(self.served.clone())
        }

        async fn click(&self, _: Uuid) -> Result<String, AdError> {
            self.click_target.clone().ok_or(AdError::NotFound)
        }
    }

    struct Reviewers(bool);

    #[async_trait]
    impl ReviewerCheck for Reviewers {
        async fn allowed(&self, _: &Viewer) -> bool {
            self.0
        }
    }

    async fn call(
        cases: Arc<StubCases>,
        allowed: bool,
        method: &str,
        uri: &str,
        body: &str,
        signed_in: bool,
    ) -> (StatusCode, HeaderMap, String) {
        let handler = Arc::new(HttpHandler::new(
            cases,
            Arc::new(Reviewers(allowed)),
            Arc::new(|_| "https://realtalk.test".to_string()),
        ));
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::from(body.to_string()))
            .unwrap();
        if signed_in {
            request.extensions_mut().insert(Identity {
                user_id: Uuid::new_v4(),
                clerk_user_id: "user_1".into(),
            });
        }
        let response = public_routes(handler.clone())
            .merge(routes(handler))
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), 1 << 16).await.unwrap();
        (status, headers, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn serving_never_exposes_the_destination() {
        let served = ad("https://www.secret.example.com/path?x=1");
        let id = served.id;
        let cases = Arc::new(StubCases {
            served: Some(served),
            ..Default::default()
        });
        let (status, headers, body) =
            call(cases, false, "GET", "/api/v1/ads?topic=news", "", false).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(
            body,
            format!(
                "{{\"ad\":{{\"id\":\"{id}\",\"headline\":\"Hello\",\"body\":\"b\",\"cta\":\"c\",\"host\":\"secret.example.com\",\"click_path\":\"/api/v1/ads/{id}/click\"}}}}\n"
            )
        );
    }

    #[tokio::test]
    async fn no_ad_is_null_and_unknown_topics_are_rejected() {
        let (status, _, body) = call(
            Arc::default(),
            false,
            "GET",
            "/api/v1/ads?topic=forums",
            "",
            false,
        )
        .await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "{\"ad\":null}\n"));
        let (status, _, body) = call(
            Arc::default(),
            false,
            "GET",
            "/api/v1/ads?topic=podcasts",
            "",
            false,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body,
            "{\"error\":\"invalid topic: topic must be news, listings or forums\"}\n"
        );
    }

    #[tokio::test]
    async fn clicking_redirects_like_go() {
        let cases = Arc::new(StubCases {
            click_target: Some("https://example.com/a?b=1&c=é".into()),
            ..Default::default()
        });
        let uri = format!("/api/v1/ads/{}/click", Uuid::new_v4());
        let (status, headers, body) = call(cases, false, "GET", &uri, "", false).await;
        assert_eq!(status, StatusCode::FOUND);
        assert_eq!(headers["location"], "https://example.com/a?b=1&c=%c3%a9");
        assert_eq!(headers["content-type"], "text/html; charset=utf-8");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(
            body,
            "<a href=\"https://example.com/a?b=1&amp;c=é\">Found</a>.\n\n"
        );
        let (status, _, _) = call(Arc::default(), false, "GET", &uri, "", false).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn advertiser_routes_need_sign_in() {
        let id = Uuid::new_v4();
        let status_path = format!("/api/v1/me/ads/{id}/status");
        let review_path = format!("/api/v1/review/ads/{id}");
        for (method, path) in [
            ("GET", "/api/v1/me/ads"),
            ("POST", "/api/v1/me/ads"),
            ("PUT", status_path.as_str()),
            ("POST", "/api/v1/me/ads/top-ups"),
            ("GET", "/api/v1/review/ads"),
            ("PATCH", review_path.as_str()),
        ] {
            let (status, _, _) = call(Arc::default(), true, method, path, "{}", false).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        }
    }

    #[tokio::test]
    async fn review_is_limited_to_reviewers() {
        let uri = format!("/api/v1/review/ads/{}", Uuid::new_v4());
        let body = r#"{"decision":"approve"}"#;
        let cases = Arc::new(StubCases::default());
        let (status, _, _) = call(cases.clone(), false, "PATCH", &uri, body, true).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(cases.reviewed.lock().unwrap().is_empty());
        let (status, _, _) = call(cases.clone(), true, "PATCH", &uri, body, true).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(*cases.reviewed.lock().unwrap(), vec!["approve"]);
        let (status, _, _) =
            call(Arc::default(), false, "GET", "/api/v1/review/ads", "", true).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn dashboard_and_ad_views_keep_the_go_shape() {
        let (_, _, body) = call(Arc::default(), false, "GET", "/api/v1/me/ads", "", true).await;
        assert_eq!(
            body,
            "{\"ads\":[],\"balance_cents\":5000,\"price_cents_per_view\":1,\"top_up_amounts\":[2500,5000,10000,25000]}\n"
        );
        let (status, _, body) =
            call(Arc::default(), false, "POST", "/api/v1/me/ads", "{}", true).await;
        assert_eq!(status, StatusCode::CREATED);
        assert!(body.contains(
            "\"status\":\"pending\",\"created_at\":\"2026-12-03T12:00:00Z\",\"views\":3,\"clicks\":1,\"spent_cents\":3}"
        ));
    }

    #[tokio::test]
    async fn create_rejects_unknown_fields() {
        let cases = Arc::new(StubCases::default());
        let body = r#"{"headline":"h","status":"active"}"#;
        let (status, _, _) = call(cases.clone(), false, "POST", "/api/v1/me/ads", body, true).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(*cases.created.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn top_up_returns_the_checkout_link() {
        let cases = Arc::new(StubCases::default());
        let (status, _, body) = call(
            cases.clone(),
            false,
            "POST",
            "/api/v1/me/ads/top-ups",
            r#"{"amount_cents":5000}"#,
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "{\"url\":\"https://checkout.stripe.test/session\"}\n");
        assert_eq!(
            *cases.top_ups.lock().unwrap(),
            vec![(5000, "https://realtalk.test".to_string())]
        );
    }
}
