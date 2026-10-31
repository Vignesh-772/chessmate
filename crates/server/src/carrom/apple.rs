//! Sign in with Apple for carrom (carrom-guys docs/api.md, "Sign in with
//! Apple", and ADR 0008).
//!
//! The identity token is checked against Apple's published keys like any
//! OpenID Connect token, and must also carry this request's nonce: the app
//! sends us the raw nonce and Apple only its SHA-256, so a token lifted from
//! one sign-in cannot be replayed into another. A nonce is spent by the one
//! request that succeeds with it.
//!
//! Apple also requires an app that offers its sign-in to revoke its tokens
//! when an account is deleted. That needs the team's Sign in with Apple key:
//! with it, each sign-in trades Apple's authorization code for a refresh
//! token, kept only to revoke it later. Without it, nothing is traded and
//! nothing can be revoked, and the server says so at boot.
//!
//! This sits beside the shared `Verifiers` rather than in them, as Play Games
//! does: its check refetches keys over the network and its proof is spent in
//! the database, neither of which the synchronous verifiers can do. Carrom's
//! `Verifiers.apple` stays empty, so no route can take an Apple token without
//! its nonce.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::jwt_crypto;
use crate::auth::verifier::{
    self, APPLE_JWKS_URL, Jwks, NoncedIdentity, OidcVerifier, VerifyError,
};
use crate::store::StoreError;

/// The provider name a client sends, and the identity's provider.
pub const PROVIDER: &str = "apple";

/// Where an authorization code is traded for Apple's tokens.
pub const TOKEN_URL: &str = "https://appleid.apple.com/auth/token";
/// Where a refresh token is revoked.
pub const REVOKE_URL: &str = "https://appleid.apple.com/auth/revoke";
/// The audience of the client secret this server signs.
const CLIENT_SECRET_AUDIENCE: &str = "https://appleid.apple.com";

/// A token naming a key we do not hold makes us refetch Apple's keys, but at
/// most this often: a stream of made-up key ids must not turn this server
/// into a load on Apple's.
const REFETCH_AT_MOST_EVERY: Duration = Duration::from_secs(60);

/// Why an Apple token did not become an identity. The messages are what a
/// client may be shown; which check failed goes to the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AppleError {
    /// The token failed a check: signature, issuer, audience, expiry or nonce.
    /// A new request to Apple, with a new nonce, is the only way on.
    #[error("sign in with apple did not accept that sign-in; try again")]
    Refused,
    /// We hold none of Apple's keys (they could not be fetched).
    #[error("sign in with apple is not answering right now; try again in a minute")]
    Unavailable,
}

/// The team's Sign in with Apple key, which signs the client secret for
/// Apple's token and revoke endpoints.
struct ClientSecret {
    team_id: String,
    key_id: String,
    key: EncodingKey,
}

#[derive(Serialize)]
struct ClientSecretClaims<'a> {
    iss: &'a str,
    iat: i64,
    exp: i64,
    aud: &'a str,
    sub: &'a str,
}

pub struct Apple {
    verifier: Arc<OidcVerifier>,
    keys_url: String,
    token_url: String,
    revoke_url: String,
    /// When the keys were last fetched on demand.
    last_fetch: Mutex<Option<Instant>>,
    http: reqwest::Client,
    secret: Option<ClientSecret>,
}

#[derive(Deserialize)]
struct TokenAnswer {
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Default, Deserialize)]
struct ErrorAnswer {
    #[serde(default)]
    error: String,
}

impl Apple {
    /// Apple sign-in for tokens minted for `audiences` (the bundle id),
    /// starting from `keys`, which may be empty.
    #[must_use]
    pub fn new(audiences: Vec<String>, keys: Jwks) -> Self {
        Self {
            verifier: Arc::new(OidcVerifier::apple(audiences, keys)),
            keys_url: APPLE_JWKS_URL.to_owned(),
            token_url: TOKEN_URL.to_owned(),
            revoke_url: REVOKE_URL.to_owned(),
            last_fetch: Mutex::new(None),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
            secret: None,
        }
    }

    /// Points the key, token and revoke calls somewhere else: a local
    /// stand-in for Apple, in tests and on a development machine.
    #[must_use]
    pub fn with_endpoints(
        mut self,
        keys_url: String,
        token_url: String,
        revoke_url: String,
    ) -> Self {
        self.keys_url = keys_url;
        self.token_url = token_url;
        self.revoke_url = revoke_url;
        self
    }

    /// Adds the team's key (the `.p8` file's PEM), which makes authorization
    /// codes traded and tokens revocable.
    ///
    /// # Errors
    /// If the PEM is not an EC private key.
    pub fn with_key(
        self,
        team_id: String,
        key_id: String,
        pem: &str,
    ) -> Result<Self, jsonwebtoken::errors::Error> {
        let key = EncodingKey::from_ec_pem(pem.as_bytes())?;
        Ok(self.with_signing_key(team_id, key_id, key))
    }

    fn with_signing_key(mut self, team_id: String, key_id: String, key: EncodingKey) -> Self {
        self.secret = Some(ClientSecret {
            team_id,
            key_id,
            key,
        });
        self
    }

    /// The verifier, for the hourly key refresh.
    #[must_use]
    pub fn verifier(&self) -> Arc<OidcVerifier> {
        self.verifier.clone()
    }

    /// Where the keys come from.
    #[must_use]
    pub fn keys_url(&self) -> &str {
        &self.keys_url
    }

    /// Whether Apple's tokens can be traded for and revoked here.
    #[must_use]
    pub fn can_revoke(&self) -> bool {
        self.secret.is_some()
    }

    /// From the environment. `CARROM_APPLE_AUDIENCES` (comma-separated, the
    /// bundle id `in.vickyapp.carromguys`) turns Apple sign-in on; unset, it
    /// is not configured. `CARROM_APPLE_TEAM_ID`, `CARROM_APPLE_KEY_ID` and
    /// `CARROM_APPLE_PRIVATE_KEY` (the `.p8` contents) add revocation. The
    /// endpoints move with `CARROM_APPLE_KEYS_URL`, `_TOKEN_URL` and
    /// `_REVOKE_URL`, for a local stand-in only.
    ///
    /// Keys that cannot be fetched at boot do not stop the server: the
    /// verifier starts empty, and the first sign-in or the hourly refresh
    /// fetches them.
    pub async fn from_env() -> Option<Self> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let audiences: Vec<String> = var("CARROM_APPLE_AUDIENCES")
            .unwrap_or_default()
            .split(',')
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty())
            .collect();
        if audiences.is_empty() {
            tracing::warn!("CARROM_APPLE_AUDIENCES not set — Sign in with Apple is disabled");
            return None;
        }
        let keys_url = var("CARROM_APPLE_KEYS_URL").unwrap_or_else(|| APPLE_JWKS_URL.to_owned());
        let keys = match verifier::fetch_jwks(&reqwest::Client::new(), &keys_url).await {
            Ok(keys) => keys,
            Err(error) => {
                tracing::error!(%error, "could not fetch Apple's signing keys at boot; the first sign-in tries again");
                Jwks { keys: Vec::new() }
            }
        };
        let apple = Self::new(audiences, keys).with_endpoints(
            keys_url,
            var("CARROM_APPLE_TOKEN_URL").unwrap_or_else(|| TOKEN_URL.to_owned()),
            var("CARROM_APPLE_REVOKE_URL").unwrap_or_else(|| REVOKE_URL.to_owned()),
        );
        let key = (
            var("CARROM_APPLE_TEAM_ID"),
            var("CARROM_APPLE_KEY_ID"),
            var("CARROM_APPLE_PRIVATE_KEY"),
        );
        let apple = match key {
            (Some(team), Some(key_id), Some(pem)) => {
                // An env file often carries the PEM on one line, with `\n`.
                let pem = if pem.contains('\n') {
                    pem
                } else {
                    pem.replace("\\n", "\n")
                };
                match EncodingKey::from_ec_pem(pem.as_bytes()) {
                    Ok(key) => {
                        tracing::info!("Sign in with Apple enabled, with token revocation");
                        apple.with_signing_key(team, key_id, key)
                    }
                    Err(error) => {
                        tracing::error!(
                            %error,
                            "CARROM_APPLE_PRIVATE_KEY is not an EC private key: Sign in with \
                             Apple works, but its tokens cannot be revoked on deletion"
                        );
                        apple
                    }
                }
            }
            _ => {
                tracing::warn!(
                    "Sign in with Apple enabled WITHOUT its key: CARROM_APPLE_TEAM_ID, \
                     CARROM_APPLE_KEY_ID or CARROM_APPLE_PRIVATE_KEY is unset, so Apple's \
                     tokens cannot be revoked when an account is deleted, as Apple requires"
                );
                apple
            }
        };
        Some(apple)
    }

    /// Who an identity token belongs to, if it carries `nonce`'s hash.
    ///
    /// # Errors
    /// [`AppleError::Refused`] for a token that fails a check, and
    /// [`AppleError::Unavailable`] when we hold no keys and cannot fetch any.
    pub async fn verify(
        &self,
        token: &str,
        nonce: Option<&str>,
    ) -> Result<NoncedIdentity, AppleError> {
        let Some(nonce) = nonce.map(str::trim).filter(|n| !n.is_empty()) else {
            tracing::warn!(check = "nonce", "an Apple sign-in came without its nonce");
            return Err(AppleError::Refused);
        };
        if self.verifier.key_count() == 0 {
            self.refetch().await;
            if self.verifier.key_count() == 0 {
                return Err(AppleError::Unavailable);
            }
        }
        let first = self.verifier.verify_nonced(token.trim(), nonce);
        let verdict = match first {
            // Apple may sign with a key published after our last fetch.
            Err(VerifyError::UnknownKey) if self.refetch().await => {
                self.verifier.verify_nonced(token.trim(), nonce)
            }
            other => other,
        };
        verdict.map_err(|error| {
            tracing::warn!(check = %error, "an Apple identity token was refused");
            AppleError::Refused
        })
    }

    /// Fetches Apple's keys now, unless that was done in the last minute.
    /// True when a new set was adopted.
    async fn refetch(&self) -> bool {
        {
            let mut last = self.last_fetch.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_some_and(|at| at.elapsed() < REFETCH_AT_MOST_EVERY) {
                return false;
            }
            *last = Some(Instant::now());
        }
        match verifier::fetch_jwks(&self.http, &self.keys_url).await {
            Ok(keys) => {
                let count = keys.keys.len();
                self.verifier.adopt(keys);
                tracing::info!(count, "fetched Apple's signing keys on demand");
                true
            }
            Err(error) => {
                tracing::warn!(%error, "could not fetch Apple's signing keys");
                false
            }
        }
    }

    /// The client secret Apple's endpoints take for `client_id`: an ES256 JWT
    /// signed with the team's key, good for five minutes.
    fn client_secret(&self, client_id: &str) -> Option<String> {
        let secret = self.secret.as_ref()?;
        let now = Utc::now().timestamp();
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(secret.key_id.clone());
        let claims = ClientSecretClaims {
            iss: &secret.team_id,
            iat: now,
            exp: now + 300,
            aud: CLIENT_SECRET_AUDIENCE,
            sub: client_id,
        };
        match jwt_crypto::encode(&header, &claims, &secret.key) {
            Ok(jwt) => Some(jwt),
            Err(error) => {
                tracing::error!(%error, "could not sign Apple's client secret");
                None
            }
        }
    }

    /// Trades an authorization code for Apple's refresh token. None without
    /// the key, or when Apple refuses; a refusal is logged, never the code.
    async fn trade(&self, client_id: &str, code: &str) -> Option<String> {
        let secret = self.client_secret(client_id)?;
        let answer = self
            .http
            .post(&self.token_url)
            .form(&[
                ("client_id", client_id),
                ("client_secret", secret.as_str()),
                ("code", code),
                ("grant_type", "authorization_code"),
            ])
            .send()
            .await;
        let response = match answer {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(%error, "could not reach Apple's token endpoint; no token kept");
                return None;
            }
        };
        let status = response.status();
        if !status.is_success() {
            let said: ErrorAnswer = response.json().await.unwrap_or_default();
            tracing::warn!(%status, apple_error = %said.error, "Apple would not trade an authorization code; no token kept");
            return None;
        }
        match response.json::<TokenAnswer>().await {
            Ok(TokenAnswer {
                refresh_token: Some(token),
            }) if !token.is_empty() => Some(token),
            _ => {
                tracing::warn!("Apple's token answer carried no refresh token");
                None
            }
        }
    }

    /// Revokes one refresh token. True when Apple confirmed it.
    async fn revoke(&self, client_id: &str, refresh_token: &str) -> bool {
        let Some(secret) = self.client_secret(client_id) else {
            return false;
        };
        let answer = self
            .http
            .post(&self.revoke_url)
            .form(&[
                ("client_id", client_id),
                ("client_secret", secret.as_str()),
                ("token", refresh_token),
                ("token_type_hint", "refresh_token"),
            ])
            .send()
            .await;
        match answer {
            Ok(response) if response.status().is_success() => true,
            Ok(response) => {
                let status = response.status();
                let said: ErrorAnswer = response.json().await.unwrap_or_default();
                tracing::warn!(%status, apple_error = %said.error, "Apple refused to revoke a token");
                false
            }
            Err(error) => {
                tracing::warn!(%error, "could not reach Apple's revoke endpoint");
                false
            }
        }
    }
}

fn nonce_key(raw: &str) -> Vec<u8> {
    Sha256::digest(raw.trim().as_bytes()).to_vec()
}

/// Whether a request that succeeded has already spent this nonce.
///
/// # Errors
/// If the database cannot be reached.
pub async fn nonce_spent(pool: &PgPool, raw: &str) -> Result<bool, StoreError> {
    let row: Option<(i32,)> =
        sqlx::query_as("select 1 from apple_nonces where nonce_hash = $1 and expires_at > now()")
            .bind(nonce_key(raw))
            .fetch_optional(pool)
            .await?;
    Ok(row.is_some())
}

/// Spends a nonce for the life of the token that carried it. False when it
/// was spent already, which a caller answers as a refused token.
///
/// # Errors
/// If the database cannot be reached.
pub async fn spend_nonce<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    raw: &str,
    token_expires_at: i64,
) -> Result<bool, StoreError> {
    // A minute past the token's own expiry, for the verifier's leeway.
    let until = DateTime::<Utc>::from_timestamp(token_expires_at, 0).unwrap_or_else(Utc::now)
        + chrono::Duration::minutes(1);
    let done = sqlx::query(
        "insert into apple_nonces (nonce_hash, expires_at) values ($1, $2) \
         on conflict (nonce_hash) do update set expires_at = excluded.expires_at \
         where apple_nonces.expires_at <= now()",
    )
    .bind(nonce_key(raw))
    .bind(until)
    .execute(executor)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Moves the token kept for an Apple ID along with the identity, when a
/// link-code redeem moves it to another account. One the receiving account
/// already keeps for that Apple ID is left as it is.
///
/// # Errors
/// If the database cannot be reached.
pub async fn move_tokens(
    conn: &mut sqlx::PgConnection,
    from: Uuid,
    to: Uuid,
    subject: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "update apple_tokens set user_id = $2 where user_id = $1 and subject = $3 \
         and not exists (select 1 from apple_tokens where user_id = $2 and subject = $3)",
    )
    .bind(from)
    .bind(to)
    .bind(subject)
    .execute(conn)
    .await?;
    Ok(())
}

/// Forgets nonces whose tokens have expired: nothing can present them again.
///
/// # Errors
/// If the database cannot be reached.
pub async fn forget_spent_nonces(pool: &PgPool) -> Result<u64, StoreError> {
    let done = sqlx::query("delete from apple_nonces where expires_at <= now()")
        .execute(pool)
        .await?;
    Ok(done.rows_affected())
}

/// After a sign-in, link or redeem that succeeded with an Apple identity:
/// trades the authorization code and keeps Apple's refresh token for this
/// `(account, Apple ID)`, replacing an earlier one, so a deletion can revoke
/// it. Without the key, or without a code, nothing happens. A failure is
/// logged and never fails the request.
pub async fn keep_authorization(
    pool: &PgPool,
    apple: &Apple,
    user: Uuid,
    signed_in: &NoncedIdentity,
    authorization_code: Option<&str>,
) {
    let Some(code) = authorization_code.map(str::trim).filter(|c| !c.is_empty()) else {
        return;
    };
    if !apple.can_revoke() {
        return;
    }
    let Some(token) = apple.trade(&signed_in.audience, code).await else {
        return;
    };
    let kept = sqlx::query(
        "insert into apple_tokens (user_id, subject, client_id, refresh_token) values ($1, $2, $3, $4) \
         on conflict (user_id, subject) do update \
         set client_id = excluded.client_id, refresh_token = excluded.refresh_token, created_at = now()",
    )
    .bind(user)
    .bind(&signed_in.identity.subject)
    .bind(&signed_in.audience)
    .bind(&token)
    .execute(pool)
    .await;
    match kept {
        Ok(_) => tracing::info!(%user, "kept Apple's refresh token for revocation on deletion"),
        Err(error) => tracing::error!(%error, %user, "could not keep Apple's refresh token"),
    }
}

/// Revokes every Apple token kept for an account, forgetting each one Apple
/// confirms. Returns how many are still kept. Called when the account is
/// deleted and again by the hourly sweep, which retries what failed.
pub async fn revoke_all(pool: &PgPool, apple: &Apple, user: Uuid) -> usize {
    let rows: Vec<(String, String, String)> = match sqlx::query_as(
        "select subject, client_id, refresh_token from apple_tokens where user_id = $1",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::error!(%error, %user, "could not read the Apple tokens to revoke");
            return 1;
        }
    };
    let mut left = 0;
    for (subject, client_id, token) in rows {
        if !apple.revoke(&client_id, &token).await {
            left += 1;
            continue;
        }
        let forgot = sqlx::query("delete from apple_tokens where user_id = $1 and subject = $2")
            .bind(user)
            .bind(&subject)
            .execute(pool)
            .await;
        match forgot {
            Ok(_) => tracing::info!(%user, "revoked an Apple token for a deleted account"),
            Err(error) => {
                left += 1;
                tracing::error!(%error, %user, "revoked an Apple token but could not forget it");
            }
        }
    }
    if left > 0 {
        tracing::warn!(%user, left, "Apple tokens still to revoke; the hourly sweep tries again");
    }
    left
}

/// The sweep's half: revokes what is still kept for every account waiting
/// to be deleted, before the sweep erases those past their grace period.
/// Returns how many tokens are still kept.
pub async fn revoke_for_deletions(pool: &PgPool, apple: Option<&Apple>) -> usize {
    let users: Vec<(Uuid,)> = match sqlx::query_as(
        "select distinct t.user_id from apple_tokens t join users u on u.id = t.user_id \
         where u.deletion_requested_at is not null",
    )
    .fetch_all(pool)
    .await
    {
        Ok(users) => users,
        Err(error) => {
            tracing::error!(%error, "could not list Apple tokens of deleted accounts");
            return 0;
        }
    };
    if users.is_empty() {
        return 0;
    }
    let Some(apple) = apple.filter(|a| a.can_revoke()) else {
        tracing::error!(
            accounts = users.len(),
            "deleted accounts hold Apple tokens, but this server has no Apple key to revoke them"
        );
        return users.len();
    };
    let mut left = 0;
    for (user,) in users {
        left += revoke_all(pool, apple, user).await;
    }
    left
}
