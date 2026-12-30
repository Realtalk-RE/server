use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use rt_core::accounts::Viewer;
use rt_core::web;
use serde::Serialize;

use crate::application::reminders::Reminders;
use crate::domain::reminders::{Reminder, ReminderError, ReminderInput};

const MAX_REMINDER_BODY: usize = 16 << 10;

pub fn reminder_routes(reminders: Arc<Reminders>) -> Router {
    Router::new()
        .route("/api/v1/reminders", get(list))
        .route("/api/v1/reminders/{id}", put(save).delete(remove))
        .with_state(reminders)
}

#[derive(Serialize)]
struct ListView {
    reminders: Vec<Reminder>,
}

fn unauthenticated() -> Response {
    web::error(StatusCode::UNAUTHORIZED, "authentication required")
}

fn not_found() -> Response {
    web::error(StatusCode::NOT_FOUND, "not found")
}

fn failure(action: &str, error: ReminderError) -> Response {
    match error {
        ReminderError::Invalid(_) => web::error(StatusCode::BAD_REQUEST, &error.to_string()),
        ReminderError::TooMany => web::error(StatusCode::UNPROCESSABLE_ENTITY, &error.to_string()),
        ReminderError::Store(error) => {
            tracing::error!(action, error = %format!("{error:#}"), "Reminder request failed");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

async fn list(State(reminders): State<Arc<Reminders>>, viewer: Viewer) -> Response {
    let Some(account_id) = viewer.user_id() else {
        return unauthenticated();
    };
    match reminders.list(account_id).await {
        Ok(found) => {
            let mut response = web::json(StatusCode::OK, &ListView { reminders: found });
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => failure("list", error),
    }
}

async fn save(
    State(reminders): State<Arc<Reminders>>,
    viewer: Viewer,
    path: Result<Path<String>, PathRejection>,
    body: Body,
) -> Response {
    let (Some(account_id), Some(clerk_user_id)) = (viewer.user_id(), viewer.clerk_user_id()) else {
        return unauthenticated();
    };
    let Ok(Path(id)) = path else {
        return not_found();
    };
    let input = web::read_body(body, MAX_REMINDER_BODY)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ReminderInput>(&bytes).ok());
    let Some(input) = input else {
        return web::error(
            StatusCode::BAD_REQUEST,
            "request body is not a valid reminder",
        );
    };
    match reminders.save(account_id, clerk_user_id, &id, input).await {
        Ok(saved) => web::json(StatusCode::OK, &saved),
        Err(error) => failure("save", error),
    }
}

async fn remove(
    State(reminders): State<Arc<Reminders>>,
    viewer: Viewer,
    path: Result<Path<String>, PathRejection>,
) -> Response {
    let Some(account_id) = viewer.user_id() else {
        return unauthenticated();
    };
    let Ok(Path(id)) = path else {
        return not_found();
    };
    match reminders.remove(account_id, &id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failure("remove", error),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use axum::body::to_bytes;
    use axum::http::Request;
    use rt_core::accounts::Identity;
    use serde_json::json;
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::*;
    use crate::application::reminders::ReminderStore;

    #[derive(Default)]
    struct FakeStore {
        kept: Mutex<Vec<Reminder>>,
        full: bool,
    }

    #[async_trait]
    impl ReminderStore for FakeStore {
        async fn list(&self, _: Uuid, _: i64) -> anyhow::Result<Vec<Reminder>> {
            Ok(self.kept.lock().unwrap().clone())
        }

        async fn save(
            &self,
            _: Uuid,
            clerk_user_id: &str,
            reminder: &Reminder,
            _: i64,
        ) -> anyhow::Result<bool> {
            assert_eq!(clerk_user_id, "user_123");
            if !self.full {
                self.kept.lock().unwrap().push(reminder.clone());
            }
            Ok(!self.full)
        }

        async fn remove(&self, _: Uuid, id: &str) -> anyhow::Result<()> {
            self.kept.lock().unwrap().retain(|kept| kept.id != id);
            Ok(())
        }
    }

    async fn call(
        store: &Arc<FakeStore>,
        method: &str,
        path: &str,
        body: serde_json::Value,
        signed_in: bool,
    ) -> (StatusCode, String) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::from(body.to_string()))
            .unwrap();
        if signed_in {
            request.extensions_mut().insert(Identity {
                user_id: Uuid::new_v4(),
                clerk_user_id: "user_123".into(),
            });
        }
        let response = reminder_routes(Arc::new(Reminders::new(store.clone())))
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    fn reminder() -> serde_json::Value {
        json!({
            "deal_key": "property:12 elm st",
            "title": " Call Ana ",
            "place": "12 Elm St",
            "href": "/watchlist?home=1",
            "at": "2026-12-31T16:00:00.000Z",
        })
    }

    #[tokio::test]
    async fn a_reminder_is_saved_listed_and_removed() {
        let store = Arc::new(FakeStore::default());
        let path = "/api/v1/reminders/1767-ab_c";
        let (status, _) = call(&store, "PUT", path, reminder(), true).await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = call(&store, "GET", "/api/v1/reminders", json!(null), true).await;
        let listed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(listed["reminders"][0]["id"], "1767-ab_c");
        assert_eq!(listed["reminders"][0]["title"], "Call Ana");
        let (status, _) = call(&store, "DELETE", path, json!(null), true).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(store.kept.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn bad_reminders_are_rejected() {
        let store = Arc::new(FakeStore::default());
        for (field, value) in [
            ("title", json!("  ")),
            ("title", json!("a".repeat(301))),
            ("href", json!("https://evil.test")),
            ("href", json!("//evil.test")),
            ("href", json!("/\\evil.test")),
            ("at", json!("soon")),
            ("extra", json!(1)),
        ] {
            let mut body = reminder();
            body[field] = value;
            let (status, _) = call(&store, "PUT", "/api/v1/reminders/a", body, true).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{field}");
        }
        let (status, _) = call(&store, "PUT", "/api/v1/reminders/a%20b", reminder(), true).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_full_account_is_told_so() {
        let store = Arc::new(FakeStore {
            full: true,
            ..Default::default()
        });
        let (status, _) = call(&store, "PUT", "/api/v1/reminders/a", reminder(), true).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn reminders_require_sign_in() {
        let store = Arc::new(FakeStore::default());
        for (method, path) in [
            ("GET", "/api/v1/reminders"),
            ("PUT", "/api/v1/reminders/a"),
            ("DELETE", "/api/v1/reminders/a"),
        ] {
            let (status, _) = call(&store, method, path, reminder(), false).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method}");
        }
    }
}
