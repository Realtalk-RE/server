use async_trait::async_trait;
use rt_auth::{ClerkOAuthVerifier, OAuthError, OAuthIdentity};

use crate::application::AccessTokenVerifier;

#[async_trait]
impl AccessTokenVerifier for ClerkOAuthVerifier {
    async fn verify_access_token(&self, access_token: &str) -> Result<OAuthIdentity, OAuthError> {
        ClerkOAuthVerifier::verify_access_token(self, access_token).await
    }
}
