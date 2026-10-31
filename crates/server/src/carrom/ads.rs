//! AdMob server-side verification (SSV): proving a rewarded-ad callback came
//! from Google before paying for it.
//!
//! AdMob signs the callback's query string with ECDSA P-256 over SHA-256.
//! The check is Google's reference verifier's (Tink's `RewardedAdsVerifier`)
//! step for step: the query is percent-decoded first, the signed content is
//! everything before `&signature=`, and `signature` and `key_id` are the
//! last two parameters. Keys are published at [`ADMOB_KEYS_URL`] and rotate,
//! so they are refetched hourly like Google's sign-in keys (see
//! `OidcVerifier`), and at once when a callback names a key we lack.

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{Duration, Instant};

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
    #[error("the callback's query is not percent-encoded UTF-8")]
    Malformed,
    #[error("the callback names {0} more than once")]
    Ambiguous(&'static str),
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

/// What a callback says, read from the content Google signed (decoded),
/// never from the URL again: a query that decodes to the signed content can
/// be split differently from it (`%26` is `&` only once decoded), and the
/// parameters acted on must be the ones the signature covers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SsvCallback {
    pub ad_unit: Option<String>,
    pub custom_data: Option<String>,
    pub transaction_id: Option<String>,
}

/// The least time between two fetches of the key file, however many
/// callbacks name keys we lack: a forged key id must not let anyone make us
/// hammer gstatic.
pub const REFETCH_AFTER: Duration = Duration::from_secs(60);

pub struct SsvVerifier {
    mode: SsvMode,
    keys: RwLock<HashMap<u64, VerifyingKey>>,
    keys_url: String,
    http: reqwest::Client,
    /// When the key file was last asked for; one fetch at a time.
    last_fetch: tokio::sync::Mutex<Option<Instant>>,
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

/// Percent-decodes a query as `java.net.URI#getQuery` does: `%XX` only, `+`
/// left alone. A stray `%` or bytes that are not UTF-8 are refused, where
/// Java's `URI` would throw or substitute.
fn percent_decode(raw: &str) -> Result<String, SsvError> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3).ok_or(SsvError::Malformed)?;
            let hex = std::str::from_utf8(hex).map_err(|_| SsvError::Malformed)?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| SsvError::Malformed)?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| SsvError::Malformed)
}

/// The parameters we act on, from decoded content. AdMob sends each once; a
/// second one can only have been smuggled inside another value (an app's
/// `user_id` of `x&ad_unit=…`), so it is refused rather than guessed at.
fn read_callback(content: &str) -> Result<SsvCallback, SsvError> {
    let mut callback = SsvCallback::default();
    for pair in content.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (slot, name) = match name {
            "ad_unit" => (&mut callback.ad_unit, "ad_unit"),
            "custom_data" => (&mut callback.custom_data, "custom_data"),
            "transaction_id" => (&mut callback.transaction_id, "transaction_id"),
            _ => continue,
        };
        if slot.replace(value.to_owned()).is_some() {
            return Err(SsvError::Ambiguous(name));
        }
    }
    Ok(callback)
}

/// Splits a decoded query into the signed content, the signature and the key
/// id, refusing it as Tink does unless `signature` then `key_id` end it.
fn split_signed(query: &str) -> Result<(&str, &str, u64), SsvError> {
    const SIGNATURE: &str = "signature=";
    const KEY_ID: &str = "key_id=";
    let at = query.find(SIGNATURE).ok_or(SsvError::Unsigned)?;
    if at == 0 || query.as_bytes()[at - 1] != b'&' {
        return Err(SsvError::Unsigned);
    }
    let content = &query[..at - 1];
    let rest = &query[at..];
    let key_at = rest.find(KEY_ID).ok_or(SsvError::Unsigned)?;
    if key_at == 0 || rest.as_bytes()[key_at - 1] != b'&' {
        return Err(SsvError::Unsigned);
    }
    let signature = rest
        .get(SIGNATURE.len()..key_at - 1)
        .ok_or(SsvError::Unsigned)?;
    // The whole remainder must be the number, so nothing can follow key_id.
    let key_id = rest[key_at + KEY_ID.len()..]
        .parse::<u64>()
        .map_err(|_| SsvError::Unsigned)?;
    Ok((content, signature, key_id))
}

impl SsvVerifier {
    #[must_use]
    pub fn new(mode: SsvMode) -> Self {
        Self {
            mode,
            keys: RwLock::new(HashMap::new()),
            keys_url: ADMOB_KEYS_URL.to_owned(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
            last_fetch: tokio::sync::Mutex::new(None),
        }
    }

    /// Fetches keys from somewhere other than Google: a local stand-in, in
    /// tests.
    #[must_use]
    pub fn with_keys_url(mut self, url: String) -> Self {
        self.keys_url = url;
        self
    }

    #[must_use]
    pub fn mode(&self) -> SsvMode {
        self.mode
    }

    /// Replaces the key set with a freshly fetched one.
    pub fn adopt(&self, keys: HashMap<u64, VerifyingKey>) {
        *self.keys.write().unwrap_or_else(|e| e.into_inner()) = keys;
    }

    fn knows(&self, key_id: u64) -> bool {
        self.keys
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&key_id)
    }

    /// Checks a callback's raw query string, exactly as it arrived, and
    /// returns what it says.
    ///
    /// # Errors
    /// Which check failed, so a key rotation does not look like forgery.
    pub fn verify(&self, raw_query: &str) -> Result<SsvCallback, SsvError> {
        let query = percent_decode(raw_query)?;
        if self.mode == SsvMode::InsecureDev {
            return read_callback(&query);
        }
        let (content, signature, key_id) = split_signed(&query)?;
        let key = self
            .keys
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key_id)
            .cloned()
            .ok_or(SsvError::UnknownKey(key_id))?;
        // Web-safe base64; padding varies, so it is stripped and not required.
        let der = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(signature.trim_end_matches('='))
            .map_err(|_| SsvError::BadSignature)?;
        let signature = Signature::from_der(&der).map_err(|_| SsvError::BadSignature)?;
        key.verify(content.as_bytes(), &signature)
            .map_err(|_| SsvError::BadSignature)?;
        read_callback(content)
    }

    /// As [`verify`](Self::verify), but a callback signed with a key we do
    /// not hold fetches Google's key file first (at most once a
    /// [`REFETCH_AFTER`]) and is checked again: a rotation is picked up by
    /// its first callback, not by the next hourly refresh.
    ///
    /// # Errors
    /// As `verify`.
    pub async fn verify_fetching(&self, raw_query: &str) -> Result<SsvCallback, SsvError> {
        match self.verify(raw_query) {
            Err(SsvError::UnknownKey(key_id)) => {
                if self.refetch_for(key_id).await {
                    self.verify(raw_query)
                } else {
                    Err(SsvError::UnknownKey(key_id))
                }
            }
            checked => checked,
        }
    }

    /// Fetches the key file for a callback naming `key_id`, unless another
    /// callback just did (and found it, or did not). Whether to check again.
    async fn refetch_for(&self, key_id: u64) -> bool {
        let mut last = self.last_fetch.lock().await;
        // Whoever held the lock may have fetched it already.
        if self.knows(key_id) {
            return true;
        }
        if last.is_some_and(|at| at.elapsed() < REFETCH_AFTER) {
            return false;
        }
        *last = Some(Instant::now());
        match self.fetch().await {
            Ok(keys) => {
                tracing::info!(
                    key_id,
                    count = keys.len(),
                    "fetched AdMob SSV keys for an unknown key id"
                );
                self.adopt(keys);
                true
            }
            Err(error) => {
                tracing::warn!(%error, key_id, "could not fetch AdMob SSV keys for an unknown key id");
                false
            }
        }
    }

    async fn fetch(&self) -> Result<HashMap<u64, VerifyingKey>, SsvError> {
        fetch_keys(&self.http, &self.keys_url).await
    }

    /// Fetches the key file now, whatever the rate limit, and adopts it.
    /// The scheduled refresh; it also counts as the last fetch.
    ///
    /// # Errors
    /// If the file cannot be fetched or read; the keys held are kept.
    pub async fn refresh(&self) -> Result<usize, SsvError> {
        let mut last = self.last_fetch.lock().await;
        *last = Some(Instant::now());
        let keys = self.fetch().await?;
        let count = keys.len();
        self.adopt(keys);
        Ok(count)
    }
}

/// Fetches Google's current AdMob verification keys from `url`.
///
/// # Errors
/// If the file cannot be fetched or read.
pub async fn fetch_keys(
    http: &reqwest::Client,
    url: &str,
) -> Result<HashMap<u64, VerifyingKey>, SsvError> {
    let body = http
        .get(url)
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
/// callbacks signed with a key we have. It is tried again after a minute,
/// not `every`, so a failed fetch at boot does not leave the server with no
/// keys for an hour.
pub async fn refresh_forever(verifier: std::sync::Arc<SsvVerifier>, every: Duration) {
    loop {
        let wait = match verifier.refresh().await {
            Ok(count) => {
                tracing::debug!(count, "refreshed AdMob SSV keys");
                every
            }
            Err(error) => {
                tracing::warn!(%error, "could not refresh AdMob SSV keys; keeping the ones we have");
                REFETCH_AFTER.min(every)
            }
        };
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests;
