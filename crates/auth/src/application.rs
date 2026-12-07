use std::sync::Arc;

use async_trait::async_trait;
use rt_core::accounts::{AccountService, Identity};
use uuid::Uuid;

use crate::domain::{AuthError, ClerkIdentity, bearer_token};

#[async_trait]
pub trait TokenVerifier: Send + Sync {
    async fn verify(&self, token: &str) -> anyhow::Result<ClerkIdentity>;
}

#[async_trait]
pub trait AccountProvisioner: Send + Sync {
    async fn ensure_account(&self, clerk_user_id: &str) -> anyhow::Result<Uuid>;
}

#[async_trait]
impl AccountProvisioner for AccountService {
    async fn ensure_account(&self, clerk_user_id: &str) -> anyhow::Result<Uuid> {
        Ok(AccountService::ensure_account(self, clerk_user_id).await?)
    }
}

pub struct AuthService {
    verifier: Arc<dyn TokenVerifier>,
    provisioner: Arc<dyn AccountProvisioner>,
}

impl AuthService {
    pub fn new(verifier: Arc<dyn TokenVerifier>, provisioner: Arc<dyn AccountProvisioner>) -> Self {
        Self {
            verifier,
            provisioner,
        }
    }

    pub async fn authenticate(&self, authorization: &str) -> Result<Identity, AuthError> {
        let token = bearer_token(authorization)
            .ok_or_else(|| AuthError::Unauthenticated("no bearer token".into()))?;
        let identity = self
            .verifier
            .verify(token)
            .await
            .map_err(|error| AuthError::Unauthenticated(format!("{error:#}")))?;
        if identity.user_id.is_empty() {
            return Err(AuthError::Unauthenticated("token has no subject".into()));
        }
        let user_id = self
            .provisioner
            .ensure_account(&identity.user_id)
            .await
            .map_err(AuthError::Provision)?;
        Ok(Identity {
            user_id,
            clerk_user_id: identity.user_id,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct VerifierStub(pub Option<&'static str>);

    #[async_trait]
    impl TokenVerifier for VerifierStub {
        async fn verify(&self, _: &str) -> anyhow::Result<ClerkIdentity> {
            let user_id = self.0.ok_or_else(|| anyhow::anyhow!("bad token"))?;
            Ok(ClerkIdentity {
                user_id: user_id.to_string(),
            })
        }
    }

    pub(crate) struct ProvisionerStub(pub Option<Uuid>);

    #[async_trait]
    impl AccountProvisioner for ProvisionerStub {
        async fn ensure_account(&self, _: &str) -> anyhow::Result<Uuid> {
            self.0
                .ok_or_else(|| anyhow::anyhow!("database unavailable"))
        }
    }

    pub(crate) fn service(user: Option<&'static str>, account: Option<Uuid>) -> AuthService {
        AuthService::new(
            Arc::new(VerifierStub(user)),
            Arc::new(ProvisionerStub(account)),
        )
    }

    #[tokio::test]
    async fn returns_the_provisioned_account() {
        let account = Uuid::new_v4();
        let identity = service(Some("user_1"), Some(account))
            .authenticate("bearer abc")
            .await
            .unwrap();
        assert_eq!(identity.user_id, account);
        assert_eq!(identity.clerk_user_id, "user_1");
    }

    #[tokio::test]
    async fn rejects_invalid_tokens() {
        for header in ["", "Bearer", "Bearer ", "Basic abc"] {
            let result = service(Some("user_1"), Some(Uuid::new_v4()))
                .authenticate(header)
                .await;
            assert!(matches!(result, Err(AuthError::Unauthenticated(_))));
        }
        let result = service(None, None).authenticate("Bearer abc").await;
        assert!(matches!(result, Err(AuthError::Unauthenticated(_))));
        let result = service(Some(""), None).authenticate("Bearer abc").await;
        assert!(matches!(result, Err(AuthError::Unauthenticated(_))));
    }

    #[tokio::test]
    async fn reports_provisioning_failures_separately() {
        let result = service(Some("user_1"), None)
            .authenticate("Bearer abc")
            .await;
        assert!(matches!(result, Err(AuthError::Provision(_))));
    }
}
