//! Where the served configuration comes from, and how often we go and get it.
//!
//! Two sources, chosen at startup:
//!
//! - **Database** — the `app_config` table, written by `PUT /v1/app-config`.
//!   No external dependency, no cost, and the config lives in the same backup
//!   as everything else.
//! - **Firebase Remote Config** — toggled from the Firebase console, which is
//!   the point: switching a feature off should not need a deploy, an admin
//!   token, or a shell.
//!
//! Both sit behind one cache, and the cache is not an optimisation. Before it,
//! every flag check was a database round trip; against Remote Config the same
//! code would have been a billed HTTP request per check, which is the sort of
//! thing you discover on an invoice.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use sqlx::PgPool;
use tokio::sync::RwLock;

use crate::config::{AppConfig, BuildFloor, Maintenance, UpdatePrompt, flag};
use crate::store;

/// How long a fetched document is served before we look again.
///
/// A minute is well inside Remote Config's free tier at any traffic level —
/// the cost is per *fetch*, and this is one fetch a minute for the whole
/// server rather than one per request — while still meaning somebody flipping
/// a switch in the console sees it take effect before they have finished
/// wondering whether it worked.
const DEFAULT_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Database,
    Firebase,
}

impl Source {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "db" | "database" | "postgres" => Some(Self::Database),
            "firebase" | "remote_config" | "remoteconfig" => Some(Self::Firebase),
            _ => None,
        }
    }
}

struct Cached {
    document: AppConfig,
    fetched_at: Instant,
}

/// The configuration the server is serving, cached.
pub struct ConfigService {
    source: Source,
    db: PgPool,
    firebase: Option<RemoteConfig>,
    cache: RwLock<Option<Cached>>,
    ttl: Duration,
    /// The ETag of the template behind the cached document, so a poll can ask
    /// "has this changed" rather than "give me this again".
    etag: RwLock<Option<String>>,
}

impl ConfigService {
    #[must_use]
    pub fn database(db: PgPool) -> Self {
        Self {
            source: Source::Database,
            db,
            firebase: None,
            cache: RwLock::new(None),
            ttl: DEFAULT_TTL,
            etag: RwLock::new(None),
        }
    }

    #[must_use]
    pub fn firebase(db: PgPool, remote: RemoteConfig) -> Self {
        Self {
            source: Source::Firebase,
            db,
            firebase: Some(remote),
            cache: RwLock::new(None),
            ttl: DEFAULT_TTL,
            etag: RwLock::new(None),
        }
    }

    #[must_use]
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    #[must_use]
    pub fn source(&self) -> Source {
        self.source
    }

    /// The current document, from cache when it is fresh enough.
    ///
    /// Never fails. A source that cannot be reached leaves the last good
    /// document in place, and if there has never been one the compiled-in
    /// default is served — every flag on. Failing open is deliberate: a
    /// configuration outage must not be able to switch the product off, which
    /// is a far worse failure than briefly serving something somebody meant to
    /// disable.
    pub async fn current(&self) -> AppConfig {
        if let Some(cached) = self.cache.read().await.as_ref()
            && cached.fetched_at.elapsed() < self.ttl
        {
            return cached.document.clone();
        }
        self.refresh().await
    }

    /// Fetches regardless of the cache, and stores what it gets.
    pub async fn refresh(&self) -> AppConfig {
        let fetched = match self.source {
            Source::Database => store::load_config(&self.db).await.ok(),
            Source::Firebase => match self.firebase.as_ref() {
                Some(remote) => {
                    let known = self.etag.read().await.clone();
                    match remote.fetch_if_changed(known.as_deref()).await {
                        // Unchanged. Nothing to store, but the cached document
                        // is provably current, so let the caller below restamp
                        // it rather than re-asking on every request.
                        Ok((None, _)) => {
                            if let Some(cached) = self.cache.write().await.as_mut() {
                                cached.fetched_at = Instant::now();
                            }
                            None
                        }
                        Ok((Some(document), tag)) => {
                            *self.etag.write().await = tag;
                            Some(document)
                        }
                        Err(error) => {
                            tracing::warn!(%error, "remote config fetch failed");
                            None
                        }
                    }
                }
                None => None,
            },
        };

        let mut cache = self.cache.write().await;
        match fetched {
            Some(document) => {
                *cache = Some(Cached {
                    document: document.clone(),
                    fetched_at: Instant::now(),
                });
                document
            }
            // Serve the stale copy rather than nothing. Its age is not extended:
            // the next call tries again.
            None => cache
                .as_ref()
                .map_or_else(AppConfig::default, |c| c.document.clone()),
        }
    }

    /// Drops the cache, so the next read goes to the source.
    ///
    /// Called after a write through `PUT /v1/app-config`, which would otherwise
    /// take up to a TTL to take effect on the very server that just accepted it.
    pub async fn invalidate(&self) {
        *self.cache.write().await = None;
        // The ETag has to go too, or the next fetch is answered 304 and the
        // write that just happened is invisible to the server that made it.
        *self.etag.write().await = None;
    }
}

/// Polls the source forever, so a change lands without waiting for a request.
///
/// Firebase Remote Config has no way to push a template change to a server —
/// the real-time listener is a client SDK feature and there is no webhook. So
/// "listening" is a poll, and the ETag is what makes it honest: an unchanged
/// template costs a request with no body, which is cheap enough to do every
/// few seconds.
///
/// Without this, a change only lands when a request happens to arrive after
/// the TTL expired — so on a quiet server a flag could sit unapplied
/// indefinitely, which is the opposite of what a kill switch is for.
pub async fn watch_forever(service: std::sync::Arc<ConfigService>, every: Duration) {
    let mut tick = tokio::time::interval(every);
    // The first tick is immediate and the boot path has already fetched, so
    // skip straight to waiting.
    tick.tick().await;
    let mut last = service.current().await.config_version;
    loop {
        tick.tick().await;
        let version = service.refresh().await.config_version;
        if version != last {
            tracing::info!(from = last, to = version, "configuration changed");
            last = version;
        }
    }
}

// ---- Firebase Remote Config ----------------------------------------------

/// A Google service account, as downloaded from the Firebase console.
#[derive(Debug, Clone, Deserialize)]
pub struct ServiceAccount {
    pub project_id: String,
    pub private_key: String,
    pub client_email: String,
}

#[derive(Debug, thiserror::Error)]
pub enum RemoteConfigError {
    #[error("service account is not valid JSON: {0}")]
    BadAccount(#[from] serde_json::Error),
    #[error("could not sign the token request: {0}")]
    Sign(#[from] jsonwebtoken::errors::Error),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("google refused the token request: {0}")]
    Token(String),
    #[error("remote config returned {0}")]
    Status(reqwest::StatusCode),
}

struct AccessToken {
    value: String,
    expires_at: Instant,
}

/// Reads the configuration out of Firebase Remote Config.
pub struct RemoteConfig {
    account: ServiceAccount,
    http: reqwest::Client,
    token: RwLock<Option<AccessToken>>,
}

impl RemoteConfig {
    /// # Errors
    /// If the service account JSON cannot be parsed.
    pub fn new(service_account_json: &str) -> Result<Self, RemoteConfigError> {
        let account: ServiceAccount = serde_json::from_str(service_account_json)?;
        Ok(Self {
            account,
            http: reqwest::Client::new(),
            token: RwLock::new(None),
        })
    }

    #[must_use]
    pub fn project_id(&self) -> &str {
        &self.account.project_id
    }

    /// A Google access token, minted from the service account and reused.
    ///
    /// Tokens last an hour; treated as expiring five minutes early so a request
    /// cannot go out holding one that dies in flight.
    async fn access_token(&self) -> Result<String, RemoteConfigError> {
        if let Some(token) = self.token.read().await.as_ref()
            && token.expires_at > Instant::now()
        {
            return Ok(token.value.clone());
        }

        #[derive(serde::Serialize)]
        struct Claims<'a> {
            iss: &'a str,
            scope: &'a str,
            aud: &'a str,
            exp: i64,
            iat: i64,
        }

        let now = chrono::Utc::now().timestamp();
        let assertion = jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
            &Claims {
                iss: &self.account.client_email,
                scope: "https://www.googleapis.com/auth/firebase.remoteconfig",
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
            return Err(RemoteConfigError::Token(body));
        }

        let token: TokenResponse = response.json().await?;
        let value = token.access_token.clone();
        *self.token.write().await = Some(AccessToken {
            value: token.access_token,
            expires_at: Instant::now() + Duration::from_secs(token.expires_in.saturating_sub(300)),
        });
        Ok(value)
    }

    /// # Errors
    /// If Google refuses the request or the response is not usable.
    pub async fn fetch(&self) -> Result<AppConfig, RemoteConfigError> {
        Ok(self.fetch_if_changed(None).await?.0.unwrap_or_default())
    }

    /// Fetches only if the template differs from the one behind [`etag`].
    ///
    /// Returns the new document and its ETag; `None` for the document means
    /// Google answered 304 and nothing has changed. That is what makes polling
    /// affordable: a watcher can ask every few seconds and pay for a body only
    /// on the rare occasions somebody actually published something.
    ///
    /// [`etag`]: https://firebase.google.com/docs/reference/remote-config/rest
    pub async fn fetch_if_changed(
        &self,
        etag: Option<&str>,
    ) -> Result<(Option<AppConfig>, Option<String>), RemoteConfigError> {
        let token = self.access_token().await?;
        let url = format!(
            "https://firebaseremoteconfig.googleapis.com/v1/projects/{}/remoteConfig",
            self.account.project_id
        );
        let mut request = self
            .http
            .get(&url)
            .bearer_auth(token)
            .header("Accept-Encoding", "gzip");
        if let Some(tag) = etag {
            request = request.header(reqwest::header::IF_NONE_MATCH, tag);
        }
        let response = request.send().await?;

        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok((None, etag.map(str::to_owned)));
        }
        if !response.status().is_success() {
            return Err(RemoteConfigError::Status(response.status()));
        }

        let fresh = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let template: Template = response.json().await?;
        let version = template
            .version
            .as_ref()
            .and_then(|v| v.version_number.clone());
        tracing::info!(
            version = version.as_deref().unwrap_or("unknown"),
            "remote config template loaded"
        );
        Ok((Some(template.into_config()), fresh))
    }
}

/// The subset of a Remote Config template we read.
#[derive(Debug, Deserialize, Default)]
struct Template {
    #[serde(default)]
    parameters: std::collections::BTreeMap<String, Parameter>,
    #[serde(default)]
    version: Option<TemplateVersion>,
}

/// Console metadata. Only the number is used, and only to say in the log which
/// publish is now live — a config change nobody can see landing is a config
/// change nobody trusts.
#[derive(Debug, Deserialize, Default)]
struct TemplateVersion {
    #[serde(default, rename = "versionNumber")]
    version_number: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct Parameter {
    #[serde(default, rename = "defaultValue")]
    default_value: Option<ParameterValue>,
}

#[derive(Debug, Deserialize, Default)]
struct ParameterValue {
    #[serde(default)]
    value: Option<String>,
}

impl Template {
    fn raw(&self, key: &str) -> Option<&str> {
        self.parameters
            .get(key)?
            .default_value
            .as_ref()?
            .value
            .as_deref()
    }

    /// Every Remote Config value is a string, including the ones the console
    /// calls booleans and JSON. Anything unset or unparseable falls back to
    /// the compiled-in default rather than failing the whole document: one
    /// mistyped parameter should cost that parameter, not the config.
    fn json<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        let raw = self.raw(key)?;
        match serde_json::from_str(raw) {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!(%error, key, "remote config parameter is not valid JSON");
                None
            }
        }
    }

    fn into_config(self) -> AppConfig {
        let default = AppConfig::default();

        // One boolean parameter per feature, named `flag_<feature>`, because a
        // row of switches in the console is what somebody actually wants to
        // use — far more than one JSON blob they have to edit by hand.
        //
        // An absent parameter is ON, matching the rule everywhere else: a
        // feature the config has never heard of belongs to a newer build.
        let flags = flag::ALL
            .iter()
            .map(|name| {
                let key = format!("flag_{name}");
                let on = self
                    .raw(&key)
                    .map(|raw| matches!(raw.trim(), "true" | "TRUE" | "True" | "1"))
                    .unwrap_or(true);
                ((*name).to_owned(), on)
            })
            .collect();

        AppConfig {
            config_version: self
                .raw("config_version")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(default.config_version),
            min_supported_build: self
                .json::<BuildFloor>("min_supported_build")
                .unwrap_or(default.min_supported_build),
            latest_build: self
                .json::<BuildFloor>("latest_build")
                .unwrap_or(default.latest_build),
            update: self
                .json::<UpdatePrompt>("update")
                .unwrap_or(default.update),
            maintenance: self
                .json::<Maintenance>("maintenance")
                .unwrap_or(default.maintenance),
            flags,
            time_controls: self
                .json::<Vec<String>>("time_controls")
                .filter(|list| !list.is_empty())
                .unwrap_or(default.time_controls),
            difficulty: self
                .json::<serde_json::Value>("difficulty")
                .unwrap_or(serde_json::Value::Null),
        }
    }
}

/// Builds the service from the environment.
///
/// `CONFIG_SOURCE=firebase` with no usable service account falls back to the
/// database and says so, rather than starting a server that cannot read its
/// own configuration.
#[must_use]
pub fn from_env(db: PgPool) -> Arc<ConfigService> {
    let ttl = std::env::var("CONFIG_TTL_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(DEFAULT_TTL, Duration::from_secs);

    let wanted = std::env::var("CONFIG_SOURCE")
        .ok()
        .and_then(|name| Source::parse(&name))
        .unwrap_or(Source::Database);

    if wanted == Source::Firebase {
        match service_account_from_env() {
            Some(json) => match RemoteConfig::new(&json) {
                Ok(remote) => {
                    tracing::info!(
                        project = remote.project_id(),
                        ttl_seconds = ttl.as_secs(),
                        "configuration from firebase remote config"
                    );
                    return Arc::new(ConfigService::firebase(db, remote).with_ttl(ttl));
                }
                Err(error) => {
                    tracing::error!(%error, "bad service account; falling back to the database");
                }
            },
            None => {
                tracing::error!(
                    "CONFIG_SOURCE=firebase but no service account; falling back to the database"
                );
            }
        }
    }

    tracing::info!(
        ttl_seconds = ttl.as_secs(),
        "configuration from the database"
    );
    Arc::new(ConfigService::database(db).with_ttl(ttl))
}

/// The service account, given inline or as a path.
///
/// A path is the better shape on a server — it keeps a multi-line private key
/// out of the process environment, where anything that dumps `environ` would
/// pick it up.
fn service_account_from_env() -> Option<String> {
    if let Ok(path) = std::env::var("FIREBASE_SERVICE_ACCOUNT_FILE")
        && !path.is_empty()
    {
        return std::fs::read_to_string(&path)
            .map_err(|error| tracing::error!(%error, path, "cannot read service account"))
            .ok();
    }
    std::env::var("FIREBASE_SERVICE_ACCOUNT")
        .ok()
        .filter(|json| !json.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(json: &str) -> Template {
        serde_json::from_str(json).expect("template")
    }

    #[test]
    fn a_source_can_be_named_several_reasonable_ways() {
        assert_eq!(Source::parse("db"), Some(Source::Database));
        assert_eq!(Source::parse("Database"), Some(Source::Database));
        assert_eq!(Source::parse(" firebase "), Some(Source::Firebase));
        assert_eq!(Source::parse("remote_config"), Some(Source::Firebase));
        assert_eq!(Source::parse("nonsense"), None);
    }

    #[test]
    fn flags_come_from_one_boolean_parameter_each() {
        // A row of switches in the console is what somebody actually wants to
        // use, rather than one JSON blob they have to edit by hand.
        let config = template(
            r#"{"parameters": {
                "flag_rooms":       {"defaultValue": {"value": "false"}},
                "flag_tournaments": {"defaultValue": {"value": "true"}}
            }}"#,
        )
        .into_config();

        assert!(!config.flag(flag::ROOMS));
        assert!(config.flag(flag::TOURNAMENTS));
    }

    #[test]
    fn a_flag_the_console_has_never_heard_of_is_on() {
        // Same rule as everywhere else: a feature missing from config belongs
        // to a newer build, and defaulting it off would break every release
        // the moment it shipped ahead of a console change.
        let config = template(r#"{"parameters": {}}"#).into_config();
        for name in flag::ALL {
            assert!(config.flag(name), "{name} should default on");
        }
    }

    #[test]
    fn only_an_explicit_true_is_true() {
        let config = template(
            r#"{"parameters": {
                "flag_voice":  {"defaultValue": {"value": "no"}},
                "flag_online": {"defaultValue": {"value": "1"}},
                "flag_push":   {"defaultValue": {"value": ""}}
            }}"#,
        )
        .into_config();

        assert!(!config.flag(flag::VOICE), "`no` is not true");
        assert!(
            config.flag(flag::ONLINE),
            "`1` is how a console writes true"
        );
        assert!(!config.flag(flag::PUSH), "an empty value is not true");
    }

    #[test]
    fn structured_parameters_are_json_strings() {
        let config = template(
            r#"{"parameters": {
                "config_version":     {"defaultValue": {"value": "42"}},
                "min_supported_build":{"defaultValue": {"value": "{\"android\":1400,\"ios\":1398}"}},
                "time_controls":      {"defaultValue": {"value": "[\"3+2\",\"5+0\"]"}}
            }}"#,
        )
        .into_config();

        assert_eq!(config.config_version, 42);
        assert_eq!(config.min_supported_build.android, 1400);
        assert_eq!(config.min_supported_build.ios, 1398);
        assert_eq!(config.time_controls, vec!["3+2", "5+0"]);
    }

    #[test]
    fn one_mistyped_parameter_costs_that_parameter_and_nothing_else() {
        // A single bad value must not take the whole document down with it —
        // that would be a config outage caused by a typo in a console field.
        let config = template(
            r#"{"parameters": {
                "min_supported_build": {"defaultValue": {"value": "not json at all"}},
                "time_controls":       {"defaultValue": {"value": "[\"1+0\"]"}},
                "flag_rooms":          {"defaultValue": {"value": "false"}}
            }}"#,
        )
        .into_config();

        let fallback = AppConfig::default();
        assert_eq!(
            config.min_supported_build, fallback.min_supported_build,
            "the bad one falls back"
        );
        assert_eq!(
            config.time_controls,
            vec!["1+0"],
            "the good ones still apply"
        );
        assert!(!config.flag(flag::ROOMS));
    }

    #[test]
    fn an_empty_time_control_list_falls_back_rather_than_stranding_everyone() {
        // An empty list would leave the client with nothing to queue for,
        // which reads as the whole product being broken.
        let config =
            template(r#"{"parameters": {"time_controls": {"defaultValue": {"value": "[]"}}}}"#)
                .into_config();
        assert!(!config.time_controls.is_empty());
    }
}
