use chrono::{DateTime, Utc};
use serde::Deserialize;

#[derive(Clone)]
pub struct ClerkConfig {
    pub secret_key: String,
}

impl ClerkConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_secret(&std::env::var("CLERK_SECRET_KEY").unwrap_or_default())
    }

    fn from_secret(secret: &str) -> anyhow::Result<Self> {
        let secret_key = secret.trim().to_string();
        anyhow::ensure!(!secret_key.is_empty(), "CLERK_SECRET_KEY is required");
        Ok(Self { secret_key })
    }
}

#[derive(Debug, Clone)]
pub struct ClerkIdentity {
    pub user_id: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("authentication required: {0}")]
    Unauthenticated(String),
    #[error("provision account: {0}")]
    Provision(anyhow::Error),
}

#[derive(Debug, Deserialize)]
pub(crate) struct ClerkUser {
    #[serde(default)]
    pub(crate) email_addresses: Vec<ClerkEmail>,
    pub(crate) primary_email_address_id: Option<String>,
    pub(crate) image_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ClerkEmail {
    #[serde(default)]
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) email_address: String,
    pub(crate) verification: Option<ClerkVerification>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ClerkVerification {
    #[serde(default)]
    pub(crate) status: String,
}

#[derive(Debug, Clone)]
pub struct OAuthIdentity {
    pub clerk_user_id: String,
    pub scopes: Vec<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("invalid oauth access token")]
    InvalidAccessToken,
    #[error(transparent)]
    Unavailable(#[from] anyhow::Error),
}

#[derive(Deserialize)]
pub(crate) struct AccessTokenVerification {
    #[serde(default)]
    pub(crate) subject: String,
    #[serde(default)]
    pub(crate) scopes: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) revoked: bool,
    #[serde(default)]
    pub(crate) expired: bool,
    pub(crate) expiration: Option<i64>,
}

pub(crate) fn bearer_token(authorization: &str) -> Option<&str> {
    let (scheme, token) = authorization.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("Bearer") && !token.is_empty()).then_some(token)
}

pub(crate) fn valid_issuer(issuer: &str) -> bool {
    issuer.starts_with("https://clerk.") || issuer.contains(".clerk.accounts")
}

pub(crate) fn verified_emails_of(user: &ClerkUser) -> Vec<String> {
    let mut emails = Vec::new();
    for address in &user.email_addresses {
        let verified = address
            .verification
            .as_ref()
            .is_some_and(|verification| verification.status == "verified");
        if !verified {
            continue;
        }
        let email = address.email_address.trim().to_lowercase();
        if user.primary_email_address_id.as_deref() == Some(address.id.as_str()) {
            emails.insert(0, email);
        } else {
            emails.push(email);
        }
    }
    emails
}

pub(crate) fn identity_from(
    verification: AccessTokenVerification,
) -> Result<OAuthIdentity, OAuthError> {
    if verification.revoked || verification.expired || verification.subject.is_empty() {
        return Err(OAuthError::InvalidAccessToken);
    }
    Ok(OAuthIdentity {
        clerk_user_id: verification.subject,
        scopes: verification.scopes.unwrap_or_default(),
        expires_at: verification
            .expiration
            .and_then(|seconds| DateTime::from_timestamp(seconds, 0)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_secret_key_is_required() {
        assert!(ClerkConfig::from_secret("  ").is_err());
        assert_eq!(ClerkConfig::from_secret(" sk ").unwrap().secret_key, "sk");
    }

    #[test]
    fn only_clerk_issuers_are_accepted() {
        assert!(valid_issuer("https://clerk.example.com"));
        assert!(valid_issuer("https://x.clerk.accounts.dev"));
        assert!(!valid_issuer("https://example.com"));
    }

    #[test]
    fn verified_emails_put_the_primary_first() {
        let user: ClerkUser = serde_json::from_value(serde_json::json!({
            "primary_email_address_id": "2",
            "email_addresses": [
                {"id": "1", "email_address": "A@x.com", "verification": {"status": "verified"}},
                {"id": "2", "email_address": "B@x.com", "verification": {"status": "verified"}},
                {"id": "3", "email_address": "c@x.com", "verification": {"status": "unverified"}},
                {"id": "4", "email_address": "d@x.com", "verification": null}
            ]
        }))
        .unwrap();
        assert_eq!(verified_emails_of(&user), ["b@x.com", "a@x.com"]);
    }

    #[test]
    fn revoked_or_expired_access_tokens_are_refused() {
        let verification = |revoked, expired, subject: &str| AccessTokenVerification {
            subject: subject.to_string(),
            scopes: None,
            revoked,
            expired,
            expiration: Some(10),
        };
        assert!(identity_from(verification(true, false, "u")).is_err());
        assert!(identity_from(verification(false, true, "u")).is_err());
        assert!(identity_from(verification(false, false, "")).is_err());
        assert_eq!(
            identity_from(verification(false, false, "u"))
                .unwrap()
                .clerk_user_id,
            "u"
        );
    }
}
