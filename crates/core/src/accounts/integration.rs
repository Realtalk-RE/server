use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use uuid::Uuid;

use super::domain::Identity;

#[derive(Debug, Clone, Default)]
pub struct Viewer(pub Option<Identity>);

impl Viewer {
    pub fn user_id(&self) -> Option<Uuid> {
        self.0
            .as_ref()
            .map(|identity| identity.user_id)
            .filter(|id| !id.is_nil())
    }

    pub fn clerk_user_id(&self) -> Option<&str> {
        self.0
            .as_ref()
            .map(|identity| identity.clerk_user_id.as_str())
            .filter(|id| !id.is_empty())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Viewer {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Viewer(parts.extensions.get::<Identity>().cloned()))
    }
}
