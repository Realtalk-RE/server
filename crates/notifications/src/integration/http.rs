use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use rt_core::accounts::Viewer;
use rt_core::web;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::application::PreferenceStore;
use crate::domain::{PreferenceChange, Preferences};

const MAX_PREFERENCES_BODY: usize = 1 << 10;
const INVALID_UPDATE: &str = "article_emails or reminder_emails must be true or false";

pub struct PreferencesHandler {
    store: Arc<dyn PreferenceStore>,
}

impl PreferencesHandler {
    pub fn new(store: Arc<dyn PreferenceStore>) -> Self {
        Self { store }
    }
}

pub fn routes(handler: Arc<PreferencesHandler>) -> Router {
    Router::new()
        .route("/api/v1/me/notification-preferences", get(read).put(update))
        .with_state(handler)
}

#[derive(Serialize)]
struct PreferencesView {
    article_emails: bool,
    reminder_emails: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PreferencesUpdate {
    article_emails: Option<bool>,
    reminder_emails: Option<bool>,
}

fn unauthenticated() -> Response {
    web::error(StatusCode::UNAUTHORIZED, "authentication required")
}

fn preferences(saved: Preferences) -> Response {
    let mut response = web::json(
        StatusCode::OK,
        &PreferencesView {
            article_emails: saved.article_emails,
            reminder_emails: saved.reminder_emails,
        },
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn read(State(handler): State<Arc<PreferencesHandler>>, viewer: Viewer) -> Response {
    let Some(account_id) = viewer.user_id() else {
        return unauthenticated();
    };
    match handler.store.preferences(account_id).await {
        Ok(saved) => preferences(saved),
        Err(error) => {
            tracing::error!(error = %error, "Read notification preferences");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not load notification settings",
            )
        }
    }
}

fn requested_change(body: &[u8]) -> Option<PreferenceChange> {
    let mut decoder = serde_json::Deserializer::from_slice(body);
    let value = Value::deserialize(&mut decoder).ok()?;
    if !value.is_object() {
        return None;
    }
    let update = serde_json::from_value::<PreferencesUpdate>(value).ok()?;
    let change = PreferenceChange {
        article_emails: update.article_emails,
        reminder_emails: update.reminder_emails,
    };
    (change != PreferenceChange::default()).then_some(change)
}

async fn update(
    State(handler): State<Arc<PreferencesHandler>>,
    viewer: Viewer,
    body: Body,
) -> Response {
    let (Some(account_id), Some(clerk_user_id)) = (viewer.user_id(), viewer.clerk_user_id()) else {
        return unauthenticated();
    };
    let requested = web::read_body(body, MAX_PREFERENCES_BODY)
        .await
        .ok()
        .and_then(|bytes| requested_change(&bytes));
    let Some(change) = requested else {
        return web::error(StatusCode::BAD_REQUEST, INVALID_UPDATE);
    };
    match handler
        .store
        .change_preferences(account_id, clerk_user_id, change)
        .await
    {
        Ok(saved) => preferences(saved),
        Err(error) => {
            tracing::error!(error = %error, "Save notification preferences");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not save notification settings",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use axum::body::to_bytes;
    use axum::http::Request;
    use rt_core::accounts::Identity;
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::*;

    #[derive(Default)]
    struct FakeStore {
        saved: Mutex<Option<(String, PreferenceChange)>>,
    }

    #[async_trait]
    impl PreferenceStore for FakeStore {
        async fn preferences(&self, _: Uuid) -> anyhow::Result<Preferences> {
            Ok(Preferences::default())
        }

        async fn change_preferences(
            &self,
            _: Uuid,
            clerk_user_id: &str,
            change: PreferenceChange,
        ) -> anyhow::Result<Preferences> {
            *self.saved.lock().unwrap() = Some((clerk_user_id.to_string(), change));
            Ok(Preferences {
                article_emails: change.article_emails.unwrap_or(false),
                reminder_emails: change.reminder_emails.unwrap_or(true),
            })
        }
    }

    async fn call(
        store: Arc<FakeStore>,
        method: &str,
        body: &str,
        signed_in: bool,
    ) -> (StatusCode, String) {
        let mut request = Request::builder()
            .method(method)
            .uri("/api/v1/me/notification-preferences")
            .body(Body::from(body.to_string()))
            .unwrap();
        if signed_in {
            request.extensions_mut().insert(Identity {
                user_id: Uuid::new_v4(),
                clerk_user_id: "user_123".into(),
            });
        }
        let response = routes(Arc::new(PreferencesHandler::new(store)))
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn only_reminder_emails_start_on() {
        let (status, body) = call(Arc::default(), "GET", "", true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            "{\"article_emails\":false,\"reminder_emails\":true}\n"
        );
    }

    #[tokio::test]
    async fn saving_records_the_clerk_user() {
        let store = Arc::new(FakeStore::default());
        let (status, _) = call(store.clone(), "PUT", r#"{"article_emails":true}"#, true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            *store.saved.lock().unwrap(),
            Some((
                "user_123".to_string(),
                PreferenceChange {
                    article_emails: Some(true),
                    reminder_emails: None,
                }
            ))
        );
    }

    #[tokio::test]
    async fn reminder_emails_turn_off_alone() {
        let store = Arc::new(FakeStore::default());
        let (status, body) = call(store.clone(), "PUT", r#"{"reminder_emails":false}"#, true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            "{\"article_emails\":false,\"reminder_emails\":false}\n"
        );
        let saved = store.saved.lock().unwrap().clone().unwrap().1;
        assert_eq!(saved.article_emails, None);
    }

    #[tokio::test]
    async fn a_missing_answer_is_rejected() {
        for body in ["{}", "null", "[true]", r#"{"article_emails":null}"#, ""] {
            let (status, _) = call(Arc::default(), "PUT", body, true).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        }
    }

    #[tokio::test]
    async fn preferences_require_sign_in() {
        for method in ["GET", "PUT"] {
            let (status, _) = call(Arc::default(), method, "", false).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
    }
}
