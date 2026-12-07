use std::collections::HashMap;
use std::str::FromStr;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use jsonwebtoken::jwk::{Jwk, JwkSet};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use rt_core::accounts::{EmailDirectory, Person, PersonDirectory};
use serde::Deserialize;
use tokio::sync::RwLock;

use crate::application::TokenVerifier;
use crate::domain::{
    AccessTokenVerification, ClerkConfig, ClerkIdentity, ClerkUser, OAuthError, OAuthIdentity,
    identity_from, valid_issuer, verified_emails_of,
};

const API_BASE_URL: &str = "https://api.clerk.com/v1";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const KEY_TTL: Duration = Duration::from_secs(60 * 60);

fn http_client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()?)
}

pub struct ClerkTokenVerifier {
    secret_key: String,
    client: reqwest::Client,
    keys: RwLock<HashMap<String, (Jwk, Instant)>>,
}

#[derive(Deserialize)]
struct SessionClaims {
    #[serde(default)]
    sub: String,
    #[serde(default)]
    iss: String,
}

impl ClerkTokenVerifier {
    pub fn new(config: &ClerkConfig) -> anyhow::Result<Self> {
        Ok(Self {
            secret_key: config.secret_key.clone(),
            client: http_client()?,
            keys: RwLock::new(HashMap::new()),
        })
    }

    async fn key(&self, key_id: &str) -> anyhow::Result<Jwk> {
        if let Some((key, fetched)) = self.keys.read().await.get(key_id)
            && fetched.elapsed() < KEY_TTL
        {
            return Ok(key.clone());
        }
        let set: JwkSet = self
            .client
            .get(format!("{API_BASE_URL}/jwks"))
            .bearer_auth(&self.secret_key)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let key = set
            .find(key_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no signing key matches the token"))?;
        self.keys
            .write()
            .await
            .insert(key_id.to_string(), (key.clone(), Instant::now()));
        Ok(key)
    }
}

fn verify_with_key(token: &str, jwk: &Jwk) -> anyhow::Result<ClerkIdentity> {
    let algorithm = jwk
        .common
        .key_algorithm
        .ok_or_else(|| anyhow::anyhow!("signing key names no algorithm"))?;
    let algorithm = Algorithm::from_str(&algorithm.to_string())?;
    let mut validation = Validation::new(algorithm);
    validation.leeway = 0;
    validation.validate_aud = false;
    validation.validate_nbf = true;
    validation.required_spec_claims.clear();
    validation.required_spec_claims.insert("exp".to_string());
    let claims = decode::<SessionClaims>(token, &DecodingKey::from_jwk(jwk)?, &validation)?.claims;
    anyhow::ensure!(valid_issuer(&claims.iss), "invalid issuer {}", claims.iss);
    Ok(ClerkIdentity {
        user_id: claims.sub,
    })
}

#[async_trait]
impl TokenVerifier for ClerkTokenVerifier {
    async fn verify(&self, token: &str) -> anyhow::Result<ClerkIdentity> {
        let key_id = decode_header(token)?
            .kid
            .ok_or_else(|| anyhow::anyhow!("token names no signing key"))?;
        let key = self.key(&key_id).await?;
        verify_with_key(token, &key)
    }
}

pub struct ClerkEmailDirectory {
    secret_key: String,
    client: reqwest::Client,
}

impl ClerkEmailDirectory {
    pub fn new(config: &ClerkConfig) -> anyhow::Result<Self> {
        Ok(Self {
            secret_key: config.secret_key.clone(),
            client: http_client()?,
        })
    }

    async fn user(&self, clerk_user_id: &str) -> anyhow::Result<ClerkUser> {
        let mut url = reqwest::Url::parse(API_BASE_URL)?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("clerk API URL cannot be a base"))?
            .extend(["users", clerk_user_id]);
        Ok(self
            .client
            .get(url)
            .bearer_auth(&self.secret_key)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }
}

#[async_trait]
impl EmailDirectory for ClerkEmailDirectory {
    async fn verified_emails(&self, clerk_user_id: &str) -> anyhow::Result<Vec<String>> {
        Ok(verified_emails_of(&self.user(clerk_user_id).await?))
    }
}

#[async_trait]
impl PersonDirectory for ClerkEmailDirectory {
    async fn person(&self, clerk_user_id: &str) -> anyhow::Result<Person> {
        let user = self.user(clerk_user_id).await?;
        Ok(Person {
            verified_emails: verified_emails_of(&user),
            image_url: user.image_url.unwrap_or_default(),
        })
    }
}

pub struct ClerkOAuthVerifier {
    secret_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl ClerkOAuthVerifier {
    pub fn new(config: &ClerkConfig) -> anyhow::Result<Self> {
        Ok(Self {
            secret_key: config.secret_key.clone(),
            base_url: API_BASE_URL.to_string(),
            client: http_client()?,
        })
    }

    pub async fn verify_access_token(
        &self,
        access_token: &str,
    ) -> Result<OAuthIdentity, OAuthError> {
        let response = self
            .client
            .post(format!(
                "{}/oauth_applications/access_tokens/verify",
                self.base_url
            ))
            .bearer_auth(&self.secret_key)
            .json(&serde_json::json!({ "access_token": access_token }))
            .send()
            .await
            .map_err(|error| anyhow::anyhow!("call clerk oauth verify: {error}"))?;
        let status = response.status();
        if status.is_client_error() {
            return Err(OAuthError::InvalidAccessToken);
        }
        if status != reqwest::StatusCode::OK {
            return Err(anyhow::anyhow!("clerk oauth verify answered {}", status.as_u16()).into());
        }
        let verification: AccessTokenVerification = response
            .json()
            .await
            .map_err(|error| anyhow::anyhow!("decode clerk oauth verify: {error}"))?;
        identity_from(verification)
    }
}
