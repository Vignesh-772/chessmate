//! Google access tokens minted from a service account, cached until shortly
//! before they expire.
//!
//! Shared by everything that calls a Google API as the server: Remote Config
//! (chess) and the Play Developer API (carrom's purchase checks). One copy of
//! the assertion flow, so a fix to it reaches both.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::config_source::ServiceAccount;

#[derive(Debug, thiserror::Error)]
pub enum GoogleAuthError {
    #[error("could not sign the token request: {0}")]
    Sign(#[from] jsonwebtoken::errors::Error),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("google refused the token request: {0}")]
    Token(String),
}

struct AccessToken {
    value: String,
    expires_at: Instant,
}

pub struct ServiceAccountTokens {
    account: ServiceAccount,
    scope: &'static str,
    http: reqwest::Client,
    token: RwLock<Option<AccessToken>>,
}

impl ServiceAccountTokens {
    #[must_use]
    pub fn new(account: ServiceAccount, scope: &'static str, http: reqwest::Client) -> Self {
        Self {
            account,
            scope,
            http,
            token: RwLock::new(None),
        }
    }

    #[must_use]
    pub fn account(&self) -> &ServiceAccount {
        &self.account
    }

    /// A token for this account and scope, reused while it lasts.
    ///
    /// Tokens last an hour; treated as expiring five minutes early so a request
    /// cannot go out holding one that dies in flight.
    ///
    /// # Errors
    /// If the assertion cannot be signed or Google refuses it.
    pub async fn get(&self) -> Result<String, GoogleAuthError> {
        if let Some(token) = self.token.read().await.as_ref()
            && token.expires_at > Instant::now()
        {
            return Ok(token.value.clone());
        }

        #[derive(Serialize)]
        struct Claims<'a> {
            iss: &'a str,
            scope: &'a str,
            aud: &'a str,
            exp: i64,
            iat: i64,
        }

        let now = chrono::Utc::now().timestamp();
        let assertion = crate::auth::jwt_crypto::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
            &Claims {
                iss: &self.account.client_email,
                scope: self.scope,
                aud: "https://oauth2.googleapis.com/token",
                exp: now + 3600,
                iat: now,
            },
            &jsonwebtoken::EncodingKey::from_rsa_pem(self.account.private_key.as_bytes())?,
        )?;

        #[derive(Deserialize)]
        struct TokenResponse {
            access_token: String,
            expires_in: u64,
        }

        let response = self
            .http
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", &assertion),
            ])
            .send()
            .await?;

        if !response.status().is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(GoogleAuthError::Token(body));
        }

        let token: TokenResponse = response.json().await?;
        let value = token.access_token.clone();
        *self.token.write().await = Some(AccessToken {
            value: token.access_token,
            expires_at: Instant::now() + Duration::from_secs(token.expires_in.saturating_sub(300)),
        });
        Ok(value)
    }
}
