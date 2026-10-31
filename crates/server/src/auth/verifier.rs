//! Verifying identity tokens issued by Google, Apple and the platforms.
//!
//! The client is open source and anyone can run a modified one, so a token the
//! client *says* is valid means nothing. Every identity token is checked here
//! against the issuer's own published keys before it becomes an account.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode_header};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::auth::jwt_crypto::decode;

/// Who the token says this is, once we believe it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub provider: String,
    /// The issuer's own stable id. Never an email: Apple's private relay
    /// addresses change and emails get reassigned.
    pub subject: String,
    pub display_name: Option<String>,
    /// An address the issuer vouches for, lower-cased. None when the token has
    /// no email, the issuer has not verified it, or it is an Apple private
    /// relay address — those are per-app, so they can never match anything.
    pub verified_email: Option<String>,
}

/// Why a key set could not be fetched.
#[derive(Debug, thiserror::Error)]
pub enum JwksError {
    #[error("could not reach the issuer's key endpoint: {0}")]
    Http(#[from] reqwest::Error),
    #[error("the issuer's key endpoint returned {0}")]
    Status(reqwest::StatusCode),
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
    /// The token's `nonce` claim is missing, or is not the hash of the nonce
    /// the request sent. Without this check a token lifted from one sign-in
    /// could be replayed into another.
    #[error("the token was not issued for this request")]
    WrongNonce,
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
    #[serde(flatten)]
    email: EmailClaims,
}

/// The address claims, which Google's and Apple's tokens both carry. Read the
/// same way from a plain and a nonced token: what an app does with the address
/// is the app's rule (`accounts::EmailJoining`), not the verifier's.
#[derive(Debug, Deserialize)]
struct EmailClaims {
    #[serde(default)]
    email: Option<String>,
    /// Google sends a boolean here and Apple sends the string "true".
    #[serde(default)]
    email_verified: Option<serde_json::Value>,
    /// Apple only, and also sometimes a string.
    #[serde(default)]
    is_private_email: Option<serde_json::Value>,
}

impl EmailClaims {
    fn verified_email(&self) -> Option<String> {
        let truthy = |v: &Option<serde_json::Value>| match v {
            Some(serde_json::Value::Bool(b)) => *b,
            Some(serde_json::Value::String(s)) => s == "true",
            _ => false,
        };
        let email = self.email.as_deref()?.trim().to_lowercase();
        let relay = truthy(&self.is_private_email) || email.ends_with("@privaterelay.appleid.com");
        (truthy(&self.email_verified) && !relay && email.contains('@')).then_some(email)
    }
}

/// What a nonced token (Sign in with Apple) adds to [`IdTokenClaims`].
#[derive(Debug, Deserialize)]
struct NoncedClaims {
    sub: String,
    #[serde(default)]
    nonce: Option<String>,
    /// A string or a list; already checked against the configured audiences.
    aud: serde_json::Value,
    exp: i64,
    #[serde(flatten)]
    email: EmailClaims,
}

/// An identity from a token that carried a nonce, with what the caller needs
/// to keep that nonce spent and to talk to the issuer about this sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoncedIdentity {
    pub identity: VerifiedIdentity,
    /// The audience the token was minted for (Apple: the app's bundle id),
    /// which is the client id any later call to the issuer must name.
    pub audience: String,
    /// The token's `exp`, in Unix seconds: how long its nonce must stay spent.
    pub expires_at: i64,
}

/// The `nonce` an issuer is asked to put in a token for `raw`: the lowercase
/// hex SHA-256 of it. The app sends the raw nonce to us and only its hash to
/// the issuer, so a token seen in transit does not reveal what to send.
#[must_use]
pub fn nonce_hash(raw: &str) -> String {
    Sha256::digest(raw.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Verifies OpenID Connect identity tokens — Google and Sign in with Apple both
/// speak this.
pub struct OidcVerifier {
    provider: String,
    issuers: Vec<String>,
    audiences: Vec<String>,
    /// Swappable, because issuers rotate their signing keys.
    ///
    /// Google publishes a new key days before it signs anything with it and
    /// keeps the old one up afterwards, so a set fetched at boot works for a
    /// while and then starts rejecting every token with `UnknownKey` — days
    /// later, with no deploy in between and nothing in the logs pointing at
    /// key rotation. [`refresh_forever`] is what stops that.
    keys: std::sync::RwLock<Jwks>,
}

/// Where Google publishes its signing keys.
pub const GOOGLE_JWKS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";

/// Both spellings are valid in a Google id token and which one you get is not
/// under our control, so both are accepted.
pub const GOOGLE_ISSUERS: [&str; 2] = ["https://accounts.google.com", "accounts.google.com"];

/// Where Apple publishes the keys that sign Sign in with Apple identity tokens.
pub const APPLE_JWKS_URL: &str = "https://appleid.apple.com/auth/keys";

/// The one issuer of a Sign in with Apple identity token: Apple has one
/// spelling, unlike Google.
pub const APPLE_ISSUER: &str = "https://appleid.apple.com";

/// Fetches a key set from an issuer's JWKS endpoint.
///
/// # Errors
/// [`JwksError`] if the endpoint could not be reached or refused.
pub async fn fetch_jwks(http: &reqwest::Client, url: &str) -> Result<Jwks, JwksError> {
    let response = http.get(url).send().await?;
    if !response.status().is_success() {
        return Err(JwksError::Status(response.status()));
    }
    Ok(response.json::<Jwks>().await?)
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
            keys: std::sync::RwLock::new(keys),
        }
    }

    /// A verifier for Google id tokens.
    ///
    /// `audiences` is every OAuth client id that may appear in `aud`, and there
    /// is more than one on purpose: an Android token is minted for the **web**
    /// client id (the `serverClientId` the app passes), while an iOS token is
    /// minted for the **iOS** client id. Listing only one is the misconfiguration
    /// that makes sign-in work on one platform and fail on the other with
    /// `WrongAudience`.
    #[must_use]
    pub fn google(audiences: Vec<String>, keys: Jwks) -> Self {
        Self::new(
            "google",
            GOOGLE_ISSUERS.iter().map(|i| (*i).to_owned()).collect(),
            audiences,
            keys,
        )
    }

    /// A verifier for Sign in with Apple identity tokens.
    ///
    /// `audiences` is the app's **bundle id** (and any other app of the team
    /// that signs in here): the native sign-in sheet mints tokens for that, not
    /// for a Services ID, which only the web flow uses. The token never carries
    /// a name — Apple hands the name to the app once, on the first
    /// authorisation, and the app sends it as `display_name`.
    ///
    /// ChessMate verifies these with [`OidcVerifier::verify`]. Carrom's carry
    /// a nonce and are verified with [`OidcVerifier::verify_nonced`].
    #[must_use]
    pub fn apple(audiences: Vec<String>, keys: Jwks) -> Self {
        Self::new("apple", vec![APPLE_ISSUER.to_owned()], audiences, keys)
    }

    /// Replaces the key set with a freshly fetched one.
    pub fn adopt(&self, keys: Jwks) {
        // A poisoned lock means some other thread panicked while holding it.
        // Recovering beats leaving the server unable to verify anything ever
        // again: the data behind it is a public key set, not an invariant.
        let mut guard = self.keys.write().unwrap_or_else(|e| e.into_inner());
        *guard = keys;
    }

    /// How many keys are currently held. Zero means every token will be
    /// rejected as [`VerifyError::UnknownKey`] until a refresh succeeds.
    #[must_use]
    pub fn key_count(&self) -> usize {
        self.keys
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .keys
            .len()
    }

    /// # Errors
    /// A [`VerifyError`] naming which check failed, so a misconfigured audience
    /// does not look like an attack in the logs.
    pub fn verify(&self, token: &str) -> Result<VerifiedIdentity, VerifyError> {
        let claims: IdTokenClaims = self.claims(token)?;
        Ok(VerifiedIdentity {
            provider: self.provider.clone(),
            verified_email: claims.email.verified_email(),
            subject: claims.sub,
            display_name: claims.name,
        })
    }

    /// As [`OidcVerifier::verify`], for a token that must carry the nonce of
    /// this request: its `nonce` claim must be [`nonce_hash`] of `raw_nonce`.
    /// A token with no nonce fails, as does an empty `raw_nonce`. The name an
    /// issuer may put in the token is dropped: it is never an account's name.
    ///
    /// # Errors
    /// As [`OidcVerifier::verify`], and [`VerifyError::WrongNonce`].
    pub fn verify_nonced(
        &self,
        token: &str,
        raw_nonce: &str,
    ) -> Result<NoncedIdentity, VerifyError> {
        let claims: NoncedClaims = self.claims(token)?;
        let expected = nonce_hash(raw_nonce);
        if raw_nonce.is_empty() || claims.nonce.as_deref() != Some(expected.as_str()) {
            return Err(VerifyError::WrongNonce);
        }
        let audience = match &claims.aud {
            serde_json::Value::String(aud) => Some(aud.clone()),
            serde_json::Value::Array(list) => list
                .iter()
                .filter_map(serde_json::Value::as_str)
                .find(|aud| self.audiences.iter().any(|ours| ours == aud))
                .map(str::to_owned),
            _ => None,
        }
        .ok_or(VerifyError::WrongAudience)?;
        Ok(NoncedIdentity {
            identity: VerifiedIdentity {
                provider: self.provider.clone(),
                verified_email: claims.email.verified_email(),
                subject: claims.sub,
                display_name: None,
            },
            audience,
            expires_at: claims.exp,
        })
    }

    /// Every check but the caller's own: key id, signature, issuer, audience
    /// and expiry.
    fn claims<T: DeserializeOwned>(&self, token: &str) -> Result<T, VerifyError> {
        let header = decode_header(token).map_err(|_| VerifyError::Malformed)?;
        let kid = header.kid.ok_or(VerifyError::Malformed)?;

        // Cloned so the lock is released before the signature check rather than
        // held across it. The guard is not held over any await here, but a
        // refresh that lands mid-verification should not be made to wait on an
        // RSA verify either.
        let jwk = {
            let guard = self.keys.read().unwrap_or_else(|e| e.into_inner());
            guard.key(&kid).cloned().ok_or(VerifyError::UnknownKey)?
        };

        let key = DecodingKey::from_rsa_components(&jwk.n, &jwk.e)
            .map_err(|_| VerifyError::UnknownKey)?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&self.issuers);
        validation.set_audience(&self.audiences);
        validation.leeway = 30;

        let data = decode::<T>(token, &key, &validation).map_err(|e| {
            use jsonwebtoken::errors::ErrorKind;
            match e.kind() {
                ErrorKind::ExpiredSignature => VerifyError::Expired,
                ErrorKind::InvalidIssuer => VerifyError::WrongIssuer,
                ErrorKind::InvalidAudience => VerifyError::WrongAudience,
                ErrorKind::InvalidSignature => VerifyError::BadSignature,
                _ => VerifyError::Malformed,
            }
        })?;
        Ok(data.claims)
    }
}

/// Keeps a verifier's key set current, forever. Spawned once at boot.
///
/// A failure keeps the keys already held rather than clearing them. Google
/// being briefly unreachable is not a reason to stop believing tokens it signed
/// with a key we already have — and clearing them would turn a blip at the
/// issuer into every sign-in failing here.
pub async fn refresh_forever(
    verifier: std::sync::Arc<OidcVerifier>,
    url: String,
    every: std::time::Duration,
) {
    let http = reqwest::Client::new();
    loop {
        tokio::time::sleep(every).await;
        match fetch_jwks(&http, &url).await {
            Ok(keys) => {
                let count = keys.keys.len();
                verifier.adopt(keys);
                tracing::debug!(count, url = %url, "refreshed signing keys");
            }
            Err(e) => tracing::warn!(
                %e,
                url = %url,
                "could not refresh signing keys; keeping the ones we have"
            ),
        }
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
            verified_email: None,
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
