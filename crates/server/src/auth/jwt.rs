//! Access and refresh tokens.
//!
//! Access tokens are short-lived JWTs the client sends on every request.
//! Refresh tokens are opaque random strings, stored only as a hash, and rotated
//! on every use. Two different jobs, deliberately two different mechanisms:
//! a JWT cannot be revoked before it expires, which is fine for fifteen minutes
//! and unacceptable for thirty days.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// How old the account holder said they are.
///
/// Stored as a bracket rather than a birthdate; see the schema comment on
/// `users.age_bracket`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgeBracket {
    Under13,
    Under18,
    Adult,
}

impl AgeBracket {
    /// COPPA: under-13 accounts get no voice at all, and it is not a setting
    /// they can turn on.
    #[must_use]
    pub fn may_use_voice(self) -> bool {
        self != AgeBracket::Under13
    }

    /// Under-18 may use voice but it starts off.
    #[must_use]
    pub fn voice_defaults_on(self) -> bool {
        self == AgeBracket::Adult
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            AgeBracket::Under13 => "under_13",
            AgeBracket::Under18 => "under_18",
            AgeBracket::Adult => "adult",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "under_13" => Some(AgeBracket::Under13),
            "under_18" => Some(AgeBracket::Under18),
            "adult" => Some(AgeBracket::Adult),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// Our user id.
    pub sub: Uuid,
    pub exp: i64,
    pub iat: i64,
    pub age: AgeBracket,
    /// True for accounts that have never linked a platform identity.
    pub guest: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("token is malformed or not signed by us")]
    Invalid,
    #[error("token has expired")]
    Expired,
    #[error("could not issue a token: {0}")]
    Issue(String),
}

/// Access-token lifetime. Short, because a stolen access token cannot be
/// revoked — only outlived.
pub const ACCESS_TOKEN_TTL: Duration = Duration::minutes(15);

/// Refresh-token lifetime. Long, because it is revocable.
pub const REFRESH_TOKEN_TTL: Duration = Duration::days(30);

#[derive(Clone)]
pub struct Jwt {
    encoding: EncodingKey,
    decoding: DecodingKey,
}

impl Jwt {
    #[must_use]
    pub fn new(secret: &[u8]) -> Self {
        Self {
            encoding: EncodingKey::from_secret(secret),
            decoding: DecodingKey::from_secret(secret),
        }
    }

    /// # Errors
    /// [`TokenError::Issue`] if the token could not be signed.
    pub fn issue_access(
        &self,
        user: Uuid,
        age: AgeBracket,
        guest: bool,
        now: DateTime<Utc>,
    ) -> Result<String, TokenError> {
        let claims = Claims {
            sub: user,
            iat: now.timestamp(),
            exp: (now + ACCESS_TOKEN_TTL).timestamp(),
            age,
            guest,
        };
        encode(&Header::new(Algorithm::HS256), &claims, &self.encoding)
            .map_err(|e| TokenError::Issue(e.to_string()))
    }

    /// # Errors
    /// [`TokenError::Expired`] if the token is past its expiry, otherwise
    /// [`TokenError::Invalid`].
    pub fn verify_access(&self, token: &str) -> Result<Claims, TokenError> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 5; // clock skew between our own hosts
        decode::<Claims>(token, &self.decoding, &validation)
            .map(|data| data.claims)
            .map_err(|e| match e.kind() {
                jsonwebtoken::errors::ErrorKind::ExpiredSignature => TokenError::Expired,
                _ => TokenError::Invalid,
            })
    }
}

/// A freshly minted refresh token: the secret to hand to the client, and the
/// hash to store.
pub struct RefreshToken {
    pub secret: String,
    pub hash: Vec<u8>,
    pub expires_at: DateTime<Utc>,
}

impl RefreshToken {
    #[must_use]
    pub fn generate(now: DateTime<Utc>) -> Self {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let secret = URL_SAFE_NO_PAD.encode(bytes);
        Self {
            hash: hash_refresh(&secret),
            secret,
            expires_at: now + REFRESH_TOKEN_TTL,
        }
    }
}

/// Hash a refresh token for storage or lookup.
///
/// Plain SHA-256 rather than a password hash on purpose: these are 256 bits of
/// machine-generated randomness, not a human-chosen secret, so there is nothing
/// for a slow hash to protect against. What matters is that the database never
/// holds a usable token.
#[must_use]
pub fn hash_refresh(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt() -> Jwt {
        Jwt::new(b"test-secret-not-used-anywhere-real")
    }

    #[test]
    fn a_token_round_trips_its_claims() {
        let user = Uuid::new_v4();
        let now = Utc::now();
        let token = jwt()
            .issue_access(user, AgeBracket::Adult, false, now)
            .unwrap();
        let claims = jwt().verify_access(&token).unwrap();
        assert_eq!(claims.sub, user);
        assert_eq!(claims.age, AgeBracket::Adult);
        assert!(!claims.guest);
    }

    #[test]
    fn an_expired_token_is_reported_as_expired_not_merely_invalid() {
        // The client needs to tell "refresh me" from "sign in again".
        let long_ago = Utc::now() - Duration::hours(2);
        let token = jwt()
            .issue_access(Uuid::new_v4(), AgeBracket::Adult, false, long_ago)
            .unwrap();
        assert!(matches!(
            jwt().verify_access(&token),
            Err(TokenError::Expired)
        ));
    }

    #[test]
    fn a_token_signed_with_another_key_is_rejected() {
        let token = Jwt::new(b"someone-elses-secret")
            .issue_access(Uuid::new_v4(), AgeBracket::Adult, false, Utc::now())
            .unwrap();
        assert!(matches!(
            jwt().verify_access(&token),
            Err(TokenError::Invalid)
        ));
    }

    #[test]
    fn tampering_with_the_payload_invalidates_the_signature() {
        let token = jwt()
            .issue_access(Uuid::new_v4(), AgeBracket::Under13, false, Utc::now())
            .unwrap();
        let mut parts: Vec<&str> = token.split('.').collect();
        let forged = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&serde_json::json!({
                "sub": Uuid::new_v4(),
                "exp": (Utc::now() + Duration::hours(1)).timestamp(),
                "iat": Utc::now().timestamp(),
                "age": "adult",
                "guest": false,
            }))
            .unwrap(),
        );
        parts[1] = &forged;
        assert!(jwt().verify_access(&parts.join(".")).is_err());
    }

    #[test]
    fn refresh_tokens_are_unique_and_never_stored_in_the_clear() {
        let a = RefreshToken::generate(Utc::now());
        let b = RefreshToken::generate(Utc::now());
        assert_ne!(a.secret, b.secret);
        assert_ne!(a.hash, b.hash);
        assert_eq!(a.hash, hash_refresh(&a.secret));
        assert!(!a.hash.starts_with(a.secret.as_bytes()));
    }

    #[test]
    fn age_brackets_encode_the_voice_rules() {
        assert!(!AgeBracket::Under13.may_use_voice(), "COPPA");
        assert!(AgeBracket::Under18.may_use_voice());
        assert!(!AgeBracket::Under18.voice_defaults_on());
        assert!(AgeBracket::Adult.voice_defaults_on());
    }

    #[test]
    fn age_brackets_round_trip_through_their_stored_form() {
        for bracket in [AgeBracket::Under13, AgeBracket::Under18, AgeBracket::Adult] {
            assert_eq!(AgeBracket::parse(bracket.as_str()), Some(bracket));
        }
        assert_eq!(AgeBracket::parse("nonsense"), None);
    }
}
