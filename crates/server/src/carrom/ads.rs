//! AdMob server-side verification (SSV): proving a rewarded-ad callback came
//! from Google before paying for it.
//!
//! AdMob signs the callback's query string with ECDSA P-256 over SHA-256. The
//! signed content is everything before `&signature=`; `signature` and
//! `key_id` are always the last two parameters. Keys are published at
//! [`ADMOB_KEYS_URL`] and rotate, so they are refetched hourly like Google's
//! sign-in keys (see `OidcVerifier`).

use std::collections::HashMap;
use std::sync::RwLock;

use base64::Engine as _;
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::pkcs8::DecodePublicKey as _;
use serde::Deserialize;

pub const ADMOB_KEYS_URL: &str = "https://www.gstatic.com/admob/reward/verifier-keys.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SsvMode {
    Verify,
    /// `ADS_SSV_MODE=insecure-dev`: accept any callback. Local runs only,
    /// where there is no AdMob to sign anything.
    InsecureDev,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SsvError {
    #[error("the callback carries no signature or key id")]
    Unsigned,
    #[error("no AdMob key {0} is known")]
    UnknownKey(u64),
    #[error("the signature does not match")]
    BadSignature,
    #[error("the key file is not usable: {0}")]
    BadKeys(String),
}

#[derive(Deserialize)]
struct KeyFile {
    keys: Vec<KeyEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyEntry {
    key_id: u64,
    /// DER SubjectPublicKeyInfo, standard base64.
    base64: String,
}

pub struct SsvVerifier {
    mode: SsvMode,
    keys: RwLock<HashMap<u64, VerifyingKey>>,
}

/// Parses Google's key file.
///
/// # Errors
/// [`SsvError::BadKeys`] if it is not the published shape.
pub fn parse_keys(json: &str) -> Result<HashMap<u64, VerifyingKey>, SsvError> {
    let file: KeyFile = serde_json::from_str(json).map_err(|e| SsvError::BadKeys(e.to_string()))?;
    file.keys
        .into_iter()
        .map(|entry| {
            let der = base64::engine::general_purpose::STANDARD
                .decode(entry.base64.trim())
                .map_err(|e| SsvError::BadKeys(e.to_string()))?;
            let key = VerifyingKey::from_public_key_der(&der)
                .map_err(|e| SsvError::BadKeys(e.to_string()))?;
            Ok((entry.key_id, key))
        })
        .collect()
}

impl SsvVerifier {
    #[must_use]
    pub fn new(mode: SsvMode) -> Self {
        Self {
            mode,
            keys: RwLock::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn mode(&self) -> SsvMode {
        self.mode
    }

    /// Replaces the key set with a freshly fetched one.
    pub fn adopt(&self, keys: HashMap<u64, VerifyingKey>) {
        *self.keys.write().unwrap_or_else(|e| e.into_inner()) = keys;
    }

    /// Checks a callback's raw query string, exactly as it arrived.
    ///
    /// # Errors
    /// Which check failed, so a key rotation does not look like forgery.
    pub fn verify(&self, raw_query: &str) -> Result<(), SsvError> {
        if self.mode == SsvMode::InsecureDev {
            return Ok(());
        }
        let at = raw_query.find("&signature=").ok_or(SsvError::Unsigned)?;
        let content = &raw_query[..at];
        let mut signature = None;
        let mut key_id = None;
        for pair in raw_query[at + 1..].split('&') {
            match pair.split_once('=') {
                Some(("signature", v)) => signature = Some(v),
                Some(("key_id", v)) => key_id = v.parse::<u64>().ok(),
                _ => {}
            }
        }
        let (Some(signature), Some(key_id)) = (signature, key_id) else {
            return Err(SsvError::Unsigned);
        };
        let key = self
            .keys
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key_id)
            .copied()
            .ok_or(SsvError::UnknownKey(key_id))?;
        // Web-safe base64; padding varies, so it is stripped and not required.
        let der = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(signature.trim_end_matches('='))
            .map_err(|_| SsvError::BadSignature)?;
        let signature = Signature::from_der(&der).map_err(|_| SsvError::BadSignature)?;
        key.verify(content.as_bytes(), &signature)
            .map_err(|_| SsvError::BadSignature)
    }
}

/// Fetches Google's current AdMob verification keys.
///
/// # Errors
/// If the file cannot be fetched or read.
pub async fn fetch_keys(http: &reqwest::Client) -> Result<HashMap<u64, VerifyingKey>, SsvError> {
    let body = http
        .get(ADMOB_KEYS_URL)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| SsvError::BadKeys(e.to_string()))?
        .text()
        .await
        .map_err(|e| SsvError::BadKeys(e.to_string()))?;
    parse_keys(&body)
}

/// Keeps the keys current, forever. A failed refresh keeps the keys already
/// held: AdMob being unreachable for a moment is no reason to stop believing
/// callbacks signed with a key we have.
pub async fn refresh_forever(verifier: std::sync::Arc<SsvVerifier>, every: std::time::Duration) {
    let http = reqwest::Client::new();
    loop {
        match fetch_keys(&http).await {
            Ok(keys) => {
                tracing::debug!(count = keys.len(), "refreshed AdMob SSV keys");
                verifier.adopt(keys);
            }
            Err(error) => {
                tracing::warn!(%error, "could not refresh AdMob SSV keys; keeping the ones we have")
            }
        }
        tokio::time::sleep(every).await;
    }
}

#[cfg(test)]
mod tests;
