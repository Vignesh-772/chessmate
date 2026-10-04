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
                Some(remote) => match remote.fetch().await {
                    Ok(document) => Some(document),
                    Err(error) => {
                        tracing::warn!(%error, "remote config fetch failed");
                        None
                    }
                },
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
    }
}

/// Polls the source forever, so a change lands without waiting for a request.
///
/// Firebase Remote Config has no way to push a template change to a server —
/// the real-time listener is a client SDK feature and there is no webhook — and
/// no conditional read either, so this is a plain poll fetching the whole
/// template each time. Affordable because the template is about 7 KB, not
/// because the request is cheap.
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
    #[error(transparent)]
    Auth(#[from] crate::google_auth::GoogleAuthError),
    #[error("remote config returned {0}")]
    Status(reqwest::StatusCode),
}

/// Reads the configuration out of Firebase Remote Config.
pub struct RemoteConfig {
    tokens: crate::google_auth::ServiceAccountTokens,
    http: reqwest::Client,
}

impl RemoteConfig {
    /// # Errors
    /// If the service account JSON cannot be parsed.
    pub fn new(service_account_json: &str) -> Result<Self, RemoteConfigError> {
        let account: ServiceAccount = serde_json::from_str(service_account_json)?;
        let http = reqwest::Client::new();
        Ok(Self {
            tokens: crate::google_auth::ServiceAccountTokens::new(
                account,
                "https://www.googleapis.com/auth/firebase.remoteconfig",
                http.clone(),
            ),
            http,
        })
    }

    #[must_use]
    pub fn project_id(&self) -> &str {
        &self.tokens.account().project_id
    }

    /// A Google access token for Remote Config, minted and cached by the
    /// shared service-account flow.
    async fn access_token(&self) -> Result<String, RemoteConfigError> {
        Ok(self.tokens.get().await?)
    }

    /// Chess's document, mapped from the template.
    ///
    /// # Errors
    /// If Google refuses the request or the response is not usable.
    pub async fn fetch(&self) -> Result<AppConfig, RemoteConfigError> {
        Ok(self.template().await?.into_config())
    }

    /// The template as it stands, for an app to map onto its own document.
    /// Chess's mapping is [`RemoteConfig::fetch`]; carrom's is
    /// `carrom::remote_config`. One fetch, so the namespace and the auth below
    /// are decided once for every app.
    ///
    /// There is no conditional GET here, and not for want of trying: the Remote
    /// Config REST API returns no `ETag` header on a read at all. Its ETag is a
    /// write concern — `If-Match` on the PUT, so two people publishing at once
    /// cannot silently overwrite each other — and nothing on the read path ever
    /// answers 304.
    ///
    /// So a poll costs the whole template every time. That is affordable
    /// because the template is small, about 7 KB, and not because the request
    /// is conditional. Worth being exact about: "it is only a 304" would
    /// justify polling far harder than this actually supports.
    ///
    /// # Errors
    /// If Google refuses the request or the response is not usable.
    pub async fn template(&self) -> Result<Template, RemoteConfigError> {
        let token = self.access_token().await?;
        // The SERVER template, not the client one.
        //
        // Remote Config keeps two, and the default namespace is the client's —
        // the one app SDKs fetch. This server is not an app SDK, and mixing the
        // two would mean a flag meant for backends sitting in the template
        // every install downloads, and a client flag change quietly altering
        // what the API serves. They are separate on purpose; use the separate
        // one.
        let url = format!(
            "https://firebaseremoteconfig.googleapis.com/v1/projects/{}/namespaces/firebase-server/remoteConfig",
            self.tokens.account().project_id
        );
        let response = self
            .http
            .get(&url)
            .bearer_auth(token)
            // No `Accept-Encoding: gzip`: reqwest is built without its gzip
            // feature, so it would hand the compressed bytes to the JSON
            // decoder and every read would fail with "error decoding response
            // body". The template is a few KB; plain is fine.
            .send()
            .await?;

        if !response.status().is_success() {
            return Err(RemoteConfigError::Status(response.status()));
        }
        let template: Template = response.json().await?;
        tracing::debug!(
            project = %self.project_id(),
            version = template.version_number().unwrap_or("unknown"),
            "remote config template loaded"
        );
        Ok(template)
    }
}

/// The subset of a Remote Config template we read.
#[derive(Debug, Deserialize, Default)]
pub struct Template {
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
    /// A parameter's default value, as the string Remote Config stores every
    /// value as. `None` when the parameter is absent or has no value of its
    /// own (the console's "use in-app default").
    #[must_use]
    pub fn raw(&self, key: &str) -> Option<&str> {
        self.parameters
            .get(key)?
            .default_value
            .as_ref()?
            .value
            .as_deref()
    }

    /// Every parameter by name, in name order, with its value if it has one.
    pub fn parameters(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.parameters.iter().map(|(name, parameter)| {
            (
                name.as_str(),
                parameter
                    .default_value
                    .as_ref()
                    .and_then(|v| v.value.as_deref()),
            )
        })
    }

    /// The console's publish number, which says in the log which publish is
    /// live.
    #[must_use]
    pub fn version_number(&self) -> Option<&str> {
        self.version.as_ref()?.version_number.as_deref()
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
    service_account_from("FIREBASE_SERVICE_ACCOUNT_FILE", "FIREBASE_SERVICE_ACCOUNT")
}

/// A service account from the file `file_var` names, or else inline from
/// `inline_var`. Each app has its own pair, because each app's Remote Config
/// lives in its own Firebase project.
///
/// A file that is missing, unreadable or empty is logged and passed over, and
/// with no inline account either the caller serves configuration from the
/// database. A deployment that mounts the file before it exists must lose the
/// remote source, not the boot.
#[must_use]
pub fn service_account_from(file_var: &str, inline_var: &str) -> Option<String> {
    if let Ok(path) = std::env::var(file_var)
        && !path.is_empty()
    {
        match std::fs::read_to_string(&path) {
            Ok(json) if !json.trim().is_empty() => return Some(json),
            Ok(_) => tracing::error!(path, variable = file_var, "service account file is empty"),
            Err(error) => {
                tracing::error!(%error, path, variable = file_var, "cannot read service account");
            }
        }
    }
    std::env::var(inline_var)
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
