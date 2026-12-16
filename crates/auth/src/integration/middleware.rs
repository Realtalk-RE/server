use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use rt_core::web;

use crate::application::AuthService;
use crate::domain::AuthError;

pub async fn require(
    State(service): State<Arc<AuthService>>,
    mut request: Request,
    next: Next,
) -> Response {
    let credentials = authorization_header(&request);
    match service.authenticate(&credentials).await {
        Ok(identity) => {
            request.extensions_mut().insert(identity);
            next.run(request).await
        }
        Err(AuthError::Unauthenticated(reason)) => {
            if credentials.is_empty() {
                tracing::debug!(
                    method = %request.method(),
                    path = request.uri().path(),
                    "Anonymous request to a signed-in route"
                );
            } else {
                tracing::warn!(
                    error = %reason,
                    method = %request.method(),
                    path = request.uri().path(),
                    "Authentication rejected"
                );
            }
            web::error(StatusCode::UNAUTHORIZED, "authentication required")
        }
        Err(error) => {
            tracing::error!(%error, "Authenticate request");
            web::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not authenticate request",
            )
        }
    }
}

pub async fn optional(state: State<Arc<AuthService>>, request: Request, next: Next) -> Response {
    if authorization_header(&request).is_empty() {
        return next.run(request).await;
    }
    require(state, request, next).await
}

fn authorization_header(request: &Request) -> String {
    let header = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !header.is_empty() {
        return header.to_string();
    }
    query_token(request.uri().query().unwrap_or_default())
        .map(|token| format!("Bearer {token}"))
        .unwrap_or_default()
}

fn query_token(query: &str) -> Option<String> {
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(name, _)| name == "token")
        .map(|(_, value)| value.into_owned())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::middleware::from_fn_with_state;
    use axum::routing::get;
    use rt_core::accounts::Viewer;
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::*;
    use crate::application::tests::service;

    async fn status(
        optional_auth: bool,
        service: AuthService,
        authorization: Option<&str>,
    ) -> (StatusCode, String) {
        let handler = get(|viewer: Viewer| async move {
            viewer
                .user_id()
                .map(|id| id.to_string())
                .unwrap_or_default()
        });
        let state = Arc::new(service);
        let router: Router = if optional_auth {
            Router::new()
                .route("/", handler)
                .route_layer(from_fn_with_state(state, super::optional))
        } else {
            Router::new()
                .route("/", handler)
                .route_layer(from_fn_with_state(state, require))
        };
        let mut request = Request::builder().uri("/");
        if let Some(value) = authorization {
            request = request.header(header::AUTHORIZATION, value);
        }
        let response = router
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let code = response.status();
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        (code, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn required_auth_stores_the_account_or_rejects() {
        let account = Uuid::new_v4();
        let (code, body) = status(false, service(Some("u"), Some(account)), Some("Bearer t")).await;
        assert_eq!((code, body), (StatusCode::OK, account.to_string()));

        let (code, _) = status(false, service(Some("u"), Some(account)), None).await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);

        let (code, _) = status(false, service(Some("u"), None), Some("Bearer t")).await;
        assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn optional_auth_allows_anonymous_but_not_bad_tokens() {
        let (code, body) = status(true, service(None, None), None).await;
        assert_eq!((code, body.as_str()), (StatusCode::OK, ""));

        let (code, _) = status(true, service(None, None), Some("Bearer stale")).await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
    }
}
