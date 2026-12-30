use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use rt_auth::{AccountProvisioner, AuthService, ClerkConfig, ClerkIdentity, TokenVerifier};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

const ID: &str = "00000000-0000-0000-0000-000000000000";

const REQUIRED: &[(&str, &str)] = &[
    ("POST", "/api/v1/articles/{x}/replies"),
    ("POST", "/api/v1/billing-portal-sessions"),
    ("POST", "/api/v1/checkout-sessions"),
    ("POST", "/api/v1/deal-polls"),
    ("DELETE", "/api/v1/deal-polls/{x}"),
    ("PUT", "/api/v1/deal-polls/{x}/reason"),
    ("DELETE", "/api/v1/deal-polls/{x}/vote"),
    ("PUT", "/api/v1/deal-polls/{x}/vote"),
    ("GET", "/api/v1/deals"),
    ("DELETE", "/api/v1/deals/{x}"),
    ("PUT", "/api/v1/deals/{x}"),
    ("POST", "/api/v1/episodes/{x}/replies"),
    ("DELETE", "/api/v1/index-votes/{x}"),
    ("PUT", "/api/v1/index-votes/{x}"),
    ("POST", "/api/v1/listings"),
    ("GET", "/api/v1/listings/lookup"),
    ("POST", "/api/v1/listings/photos"),
    ("DELETE", "/api/v1/listings/{x}"),
    ("POST", "/api/v1/managers"),
    ("DELETE", "/api/v1/managers/{x}/review"),
    ("PUT", "/api/v1/managers/{x}/review"),
    ("GET", "/api/v1/me/ads"),
    ("POST", "/api/v1/me/ads"),
    ("POST", "/api/v1/me/ads/top-ups"),
    ("PUT", "/api/v1/me/ads/{x}/status"),
    ("GET", "/api/v1/me/billing"),
    ("GET", "/api/v1/me/notification-preferences"),
    ("PUT", "/api/v1/me/notification-preferences"),
    ("GET", "/api/v1/me/notifications"),
    ("POST", "/api/v1/me/notifications/read"),
    ("GET", "/api/v1/me/profile"),
    ("PUT", "/api/v1/me/profile"),
    ("DELETE", "/api/v1/me/profile/banner"),
    ("PUT", "/api/v1/me/profile/banner"),
    ("POST", "/api/v1/meter"),
    ("DELETE", "/api/v1/polls/{x}/vote"),
    ("PUT", "/api/v1/polls/{x}/vote"),
    ("GET", "/api/v1/reminders"),
    ("DELETE", "/api/v1/reminders/{x}"),
    ("PUT", "/api/v1/reminders/{x}"),
    ("GET", "/api/v1/portfolio"),
    ("POST", "/api/v1/portfolio"),
    ("DELETE", "/api/v1/portfolio/{x}"),
    ("PUT", "/api/v1/portfolio/{x}"),
    ("PUT", "/api/v1/portfolio/{x}/public"),
    ("PUT", "/api/v1/portfolio/{x}/location"),
    ("GET", "/api/v1/portfolio/town"),
    ("PUT", "/api/v1/portfolio/town"),
    ("POST", "/api/v1/posts"),
    ("DELETE", "/api/v1/posts/{x}"),
    ("PATCH", "/api/v1/posts/{x}"),
    ("DELETE", "/api/v1/posts/{x}/reaction"),
    ("PUT", "/api/v1/posts/{x}/reaction"),
    ("POST", "/api/v1/posts/{x}/replies"),
    ("DELETE", "/api/v1/posts/{x}/repost"),
    ("PUT", "/api/v1/posts/{x}/repost"),
    ("POST", "/api/v1/posts/{x}/share"),
    ("POST", "/api/v1/prices"),
    ("DELETE", "/api/v1/prices/reports/{x}"),
    ("DELETE", "/api/v1/profiles/{x}/follow"),
    ("PUT", "/api/v1/profiles/{x}/follow"),
    ("GET", "/api/v1/review/ads"),
    ("PATCH", "/api/v1/review/ads/{x}"),
    ("GET", "/api/v1/review/house-ads"),
    ("POST", "/api/v1/review/house-ads"),
    ("PUT", "/api/v1/review/house-ads/{x}"),
    ("PUT", "/api/v1/review/house-ads/{x}/status"),
    ("GET", "/api/v1/review/articles"),
    ("POST", "/api/v1/review/articles/images"),
    ("PATCH", "/api/v1/review/articles/{x}"),
    ("PUT", "/api/v1/review/articles/{x}/content"),
    ("GET", "/api/v1/review/me"),
    ("POST", "/api/v1/shared-deals"),
    ("DELETE", "/api/v1/shared-deals/{x}"),
    ("GET", "/api/v1/squad"),
    ("DELETE", "/api/v1/squad/invites/{x}"),
    ("POST", "/api/v1/squad/invites"),
    ("POST", "/api/v1/squad/invites/{x}/accept"),
    ("POST", "/api/v1/squad/invites/{x}/decline"),
    ("DELETE", "/api/v1/squad/me"),
    ("GET", "/api/v1/squad/me"),
    ("PUT", "/api/v1/squad/me"),
    ("GET", "/api/v1/squad/pros"),
    ("GET", "/api/v1/me/member"),
    ("PUT", "/api/v1/me/member"),
    ("GET", "/api/v1/wishlist"),
    ("DELETE", "/api/v1/wishlist/{x}"),
    ("PUT", "/api/v1/wishlist/{x}"),
];

const OPTIONAL: &[(&str, &str)] = &[
    ("GET", "/api/v1/articles/{x}/replies"),
    ("GET", "/api/v1/deal-polls"),
    ("GET", "/api/v1/deal-polls/{x}"),
    ("GET", "/api/v1/index-votes"),
    ("GET", "/api/v1/managers"),
    ("GET", "/api/v1/people"),
    ("GET", "/api/v1/posts"),
    ("GET", "/api/v1/posts/{x}"),
    ("GET", "/api/v1/posts/{x}/replies"),
    ("POST", "/api/v1/posts/{x}/view"),
    ("GET", "/api/v1/profiles/{x}"),
    ("GET", "/api/v1/profiles/{x}/followers"),
    ("GET", "/api/v1/profiles/{x}/following"),
    ("GET", "/api/v1/sitemap/posts"),
    ("GET", "/api/v1/traffic/summary"),
    ("POST", "/api/v1/traffic/visit"),
];

const OPEN: &[(&str, &str)] = &[
    ("GET", "/api/v1/ads"),
    ("GET", "/api/v1/ads/{x}/click"),
    ("GET", "/api/v1/article-images/{x}"),
    ("GET", "/api/v1/articles"),
    ("GET", "/api/v1/articles/{x}"),
    ("GET", "/api/v1/doors/{x}"),
    ("GET", "/api/v1/feed/concepts"),
    ("GET", "/api/v1/feed/creators"),
    ("GET", "/api/v1/geo/reverse"),
    ("GET", "/api/v1/guides/{x}/link"),
    ("GET", "/api/v1/house-ads"),
    ("GET", "/api/v1/house-ads/{x}/click"),
    ("POST", "/api/v1/house-ads/{x}/view"),
    ("GET", "/api/v1/listings"),
    ("GET", "/api/v1/listings/{x}"),
    ("GET", "/api/v1/live"),
    ("GET", "/api/v1/map/area"),
    ("GET", "/api/v1/map/layers"),
    ("GET", "/api/v1/map/places"),
    ("GET", "/api/v1/markets"),
    ("GET", "/api/v1/markets/{x}"),
    ("GET", "/api/v1/markets/{x}/layers"),
    ("GET", "/api/v1/markets/{x}/rent"),
    ("GET", "/api/v1/membership/prices"),
    ("GET", "/api/v1/podcasts"),
    ("GET", "/api/v1/podcasts/{x}/episodes"),
    ("GET", "/api/v1/prices"),
    ("GET", "/api/v1/prices/{x}"),
    ("GET", "/api/v1/profiles/{x}/doors"),
    ("GET", "/api/v1/profiles/{x}/town"),
    ("GET", "/api/v1/rents"),
    ("GET", "/api/v1/shared-deals/{x}"),
    ("GET", "/api/v1/sitemap/articles"),
    ("POST", "/api/v1/stripe/webhook"),
    ("GET", "/api/v1/videos"),
    ("GET", "/health"),
    ("GET", "/ready"),
];

struct Tokens;

#[async_trait]
impl TokenVerifier for Tokens {
    async fn verify(&self, token: &str) -> anyhow::Result<ClerkIdentity> {
        anyhow::ensure!(token == "good", "bad token");
        Ok(ClerkIdentity {
            user_id: "user_1".to_string(),
        })
    }
}

struct Accounts;

#[async_trait]
impl AccountProvisioner for Accounts {
    async fn ensure_account(&self, _: &str) -> anyhow::Result<Uuid> {
        Ok(Uuid::new_v4())
    }
}

fn app() -> Router {
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(100))
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let auth = Arc::new(AuthService::new(Arc::new(Tokens), Arc::new(Accounts)));
    let clerk = ClerkConfig {
        secret_key: "sk_test_routes".to_string(),
    };
    rt_server::compose::build(pool, auth, &clerk)
        .unwrap()
        .router
}

fn set_test_environment() {
    for (name, value) in [
        ("ALLOWED_ORIGINS", r#"["https://web.test"]"#),
        ("STRIPE_SECRET_KEY", "sk_test_routes"),
        ("STRIPE_WEBHOOK_SECRET", "whsec_test_routes"),
        ("RESEND_API_KEY", "re_test_routes"),
        ("RESEND_FROM_ADDRESS", "test@example.test"),
        ("BASE_URL", "https://api.example.test/"),
        ("SITE_URL", "https://web.test"),
        ("MCP_AUTHORIZATION_SERVER", "https://clerk.example.test"),
    ] {
        unsafe { std::env::set_var(name, value) };
    }
}

fn concrete(path: &str) -> String {
    path.replace("{x}", ID)
}

async fn send(
    app: &Router,
    client: &mut u32,
    method: &str,
    path: &str,
    headers: &[(header::HeaderName, &str)],
) -> Response {
    *client += 1;
    let mut request = Request::builder()
        .method(Method::from_bytes(method.as_bytes()).unwrap())
        .uri(concrete(path))
        .header(
            "x-forwarded-for",
            format!("10.0.{}.{}", *client / 250, *client % 250),
        );
    for (name, value) in headers {
        request = request.header(name, *value);
    }
    app.clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[test]
fn the_route_table_matches_the_go_server() {
    set_test_environment();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(check());
}

async fn check() {
    let app = app();
    let mut client = 0;
    let good = (header::AUTHORIZATION, "Bearer good");
    let bad = (header::AUTHORIZATION, "Bearer nope");

    let mut methods: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (method, path) in REQUIRED.iter().chain(OPTIONAL).chain(OPEN) {
        methods.entry(path).or_default().insert(method);
    }
    for (path, expected) in &methods {
        let response = send(
            &app,
            &mut client,
            "TRACE",
            path,
            std::slice::from_ref(&good),
        )
        .await;
        let allowed: BTreeSet<&str> = response
            .headers()
            .get(header::ALLOW)
            .unwrap_or_else(|| panic!("{path} is not mounted: {}", response.status()))
            .to_str()
            .unwrap()
            .split(',')
            .map(str::trim)
            .filter(|method| *method != "HEAD")
            .collect();
        assert_eq!(&allowed, expected, "{path}");
    }

    for (method, path) in REQUIRED {
        let response = send(&app, &mut client, method, path, &[]).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
    }
    for (method, path) in OPTIONAL {
        let rejected = send(&app, &mut client, method, path, std::slice::from_ref(&bad)).await;
        assert_eq!(
            rejected.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        let anonymous = send(&app, &mut client, method, path, &[]).await;
        assert_ne!(
            anonymous.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
    }

    for path in ["/api/v1/profiles/{x}/banner", "/api/v1/nothing"] {
        let anonymous = send(&app, &mut client, "GET", path, &[]).await;
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED, "{path}");
        let signed_in = send(&app, &mut client, "GET", path, std::slice::from_ref(&good)).await;
        assert_eq!(signed_in.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let episode_read = send(
        &app,
        &mut client,
        "GET",
        "/api/v1/episodes/{x}/replies",
        &[],
    )
    .await;
    assert_eq!(episode_read.status(), StatusCode::UNAUTHORIZED);

    let wrong_method = send(&app, &mut client, "DELETE", "/api/v1/live", &[]).await;
    assert_eq!(wrong_method.status(), StatusCode::UNAUTHORIZED);
    let outside = send(&app, &mut client, "GET", "/nothing", &[]).await;
    assert_eq!(outside.status(), StatusCode::NOT_FOUND);

    let health = send(&app, &mut client, "GET", "/health", &[]).await;
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(health.headers()["x-frame-options"], "DENY");
    let ready = send(&app, &mut client, "GET", "/ready", &[]).await;
    assert_eq!(ready.status(), StatusCode::SERVICE_UNAVAILABLE);

    let editor = send(
        &app,
        &mut client,
        "GET",
        "/.well-known/oauth-protected-resource/mcp",
        &[],
    )
    .await;
    assert_eq!(editor.status(), StatusCode::OK);
    let tools = send(&app, &mut client, "POST", "/mcp", &[]).await;
    assert_eq!(tools.status(), StatusCode::UNAUTHORIZED);

    let preflight = send(
        &app,
        &mut client,
        "OPTIONS",
        "/api/v1/posts",
        &[
            (header::ORIGIN, "https://web.test"),
            (header::ACCESS_CONTROL_REQUEST_METHOD, "POST"),
        ],
    )
    .await;
    assert_eq!(preflight.status(), StatusCode::OK);
    assert_eq!(
        preflight.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://web.test"
    );
}
