//! Verifying identity tokens issued by Google, Apple and the platforms.
//!
//! The client is open source and anyone can run a modified one, so a token the
//! client *says* is valid means nothing. Every identity token is checked here
//! against the issuer's own published keys before it becomes an account.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;

/// Who the token says this is, once we believe it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub provider: String,
    /// The issuer's own stable id. Never an email: Apple's private relay
    /// addresses change and emails get reassigned.
    pub subject: String,
    pub display_name: Option<String>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    #[error("the token is not a well-formed JWT")]
    Malformed,
    #[error("the token names a signing key we do not have")]
    UnknownKey,
    #[error("the signature does not match")]
    BadSignature,
    #[error("the token was issued by someone else")]
    WrongIssuer,
    #[error("the token was issued for a different application")]
    WrongAudience,
    #[error("the token has expired")]
    Expired,
    #[error("no verifier is configured for `{0}`")]
    UnknownProvider(String),
}

/// One public key from an issuer's JWKS.
#[derive(Debug, Clone, Deserialize)]
pub struct Jwk {
    pub kid: String,
    pub n: String,
    pub e: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Jwks {
    pub keys: Vec<Jwk>,
}

impl Jwks {
    fn key(&self, kid: &str) -> Option<&Jwk> {
        self.keys.iter().find(|k| k.kid == kid)
    }
}

#[derive(Debug, Deserialize)]
struct IdTokenClaims {
    sub: String,
    #[serde(default)]
    name: Option<String>,
}

/// Verifies OpenID Connect identity tokens — Google and Sign in with Apple both
/// speak this.
pub struct OidcVerifier {
    provider: String,
    issuers: Vec<String>,
    audiences: Vec<String>,
    keys: Jwks,
}

impl OidcVerifier {
    #[must_use]
    pub fn new(
        provider: impl Into<String>,
        issuers: Vec<String>,
        audiences: Vec<String>,
        keys: Jwks,
    ) -> Self {
        Self {
            provider: provider.into(),
            issuers,
            audiences,
            keys,
        }
    }

    /// # Errors
    /// A [`VerifyError`] naming which check failed, so a misconfigured audience
    /// does not look like an attack in the logs.
    pub fn verify(&self, token: &str) -> Result<VerifiedIdentity, VerifyError> {
        let header = decode_header(token).map_err(|_| VerifyError::Malformed)?;
        let kid = header.kid.ok_or(VerifyError::Malformed)?;
        let jwk = self.keys.key(&kid).ok_or(VerifyError::UnknownKey)?;

        let key = DecodingKey::from_rsa_components(&jwk.n, &jwk.e)
            .map_err(|_| VerifyError::UnknownKey)?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&self.issuers);
        validation.set_audience(&self.audiences);
        validation.leeway = 30;

        let data = decode::<IdTokenClaims>(token, &key, &validation).map_err(|e| {
            use jsonwebtoken::errors::ErrorKind;
            match e.kind() {
                ErrorKind::ExpiredSignature => VerifyError::Expired,
                ErrorKind::InvalidIssuer => VerifyError::WrongIssuer,
                ErrorKind::InvalidAudience => VerifyError::WrongAudience,
                ErrorKind::InvalidSignature => VerifyError::BadSignature,
                _ => VerifyError::Malformed,
            }
        })?;

        Ok(VerifiedIdentity {
            provider: self.provider.clone(),
            subject: data.claims.sub,
            display_name: data.claims.name,
        })
    }
}

/// Guest accounts.
///
/// There is nothing to verify: the client supplies its own identifier. That is
/// exactly why guests never get rated play, leaderboards or voice — the account
/// is a convenience for keeping local progress, not a claim about who anybody is.
pub struct DeviceVerifier;

impl DeviceVerifier {
    /// # Errors
    /// [`VerifyError::Malformed`] if the identifier is not a plausible opaque id.
    pub fn verify(&self, device_id: &str) -> Result<VerifiedIdentity, VerifyError> {
        let trimmed = device_id.trim();
        if trimmed.len() < 16 || trimmed.len() > 128 {
            return Err(VerifyError::Malformed);
        }
        if !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(VerifyError::Malformed);
        }
        Ok(VerifiedIdentity {
            provider: "device".to_owned(),
            subject: trimmed.to_owned(),
            display_name: None,
        })
    }
}

/// Base64url-decodes a JWT segment. Exposed for diagnostics only — never as a
/// substitute for verification.
#[must_use]
pub fn peek_segment(segment: &str) -> Option<serde_json::Value> {
    let bytes = URL_SAFE_NO_PAD.decode(segment).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guest_identifier_must_look_like_an_opaque_id() {
        let v = DeviceVerifier;
        assert!(v.verify("0123456789abcdef-ABC_def").is_ok());
        assert_eq!(v.verify("short"), Err(VerifyError::Malformed));
        assert_eq!(
            v.verify("has spaces in it and is long enough"),
            Err(VerifyError::Malformed)
        );
        assert_eq!(v.verify(&"x".repeat(200)), Err(VerifyError::Malformed));
    }

    #[test]
    fn a_guest_identity_is_marked_as_such() {
        let identity = DeviceVerifier.verify("0123456789abcdef0123").unwrap();
        assert_eq!(identity.provider, "device");
        assert!(identity.display_name.is_none());
    }

    #[test]
    fn garbage_is_not_a_token() {
        let verifier = OidcVerifier::new(
            "google",
            vec!["https://accounts.google.com".into()],
            vec!["client-id".into()],
            Jwks { keys: vec![] },
        );
        assert_eq!(verifier.verify("not-a-jwt"), Err(VerifyError::Malformed));
        assert_eq!(verifier.verify(""), Err(VerifyError::Malformed));
    }
}
