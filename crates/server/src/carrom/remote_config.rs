//! Carrom's config from Firebase Remote Config: the server template
//! (namespace `firebase-server`) of the carrom-guys project, mapped onto
//! [`CarromConfig`] (the contract of 3 October 2026, §3).
//!
//! Chess maps its template field by field (`config_source`). Carrom's mapping
//! is generic instead, so a field added to the document is a parameter the day
//! it ships, with nothing to remember here:
//!
//! - `flag_<name>` is one boolean switch per flag. An absent one keeps the
//!   compiled-in default, which is on for everything but `iap` and
//!   `stake_tables`.
//! - Every other parameter named like a top-level key of the document holds
//!   that key's value as JSON, deep-merged over the defaults: a partial object
//!   keeps the defaults for the fields it leaves out.
//! - A value that is not JSON is taken as a plain string, so `short` needs no
//!   quotes.
//! - A parameter that does not fit the document costs that parameter alone,
//!   with a warning. A typo in one console field must not be a config outage.
//!
//! The template file the console starts from is
//! `infra/carrom/remoteconfig.template.json`, published with
//! `tool/publish_server_config.py --project carrom-guys`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use sqlx::PgPool;

use super::config::{CarromConfig, CarromConfigService};
use crate::config_source::{RemoteConfig, Source, Template, service_account_from};

/// How long a fetched document is served before the next request fetches
/// again. Remote Config bills per fetch, and this is one a minute for the
/// whole server, not one per request.
pub const TTL: Duration = Duration::from_secs(60);

/// How often [`watch_forever`] fetches, so a console change lands, and is
/// logged, on a server nobody is talking to.
pub const WATCH_EVERY: Duration = Duration::from_secs(30);

const FLAG_PREFIX: &str = "flag_";

/// The document a template describes. Never fails; see the module docs.
#[must_use]
pub fn from_template(template: &Template) -> CarromConfig {
    let defaults = CarromConfig::default();
    let Ok(mut document) = serde_json::to_value(&defaults) else {
        return defaults;
    };
    let known: Vec<String> = document
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();

    // Plain parameters first and flags after, so a `flag_*` switch outranks a
    // `flags` object that names the same flag.
    for (name, raw) in template.parameters() {
        if name.starts_with(FLAG_PREFIX) {
            continue;
        }
        // No value of its own: the console's "use in-app default".
        let Some(raw) = raw else { continue };
        if !known.iter().any(|k| k == name) {
            tracing::warn!(
                parameter = name,
                "remote config parameter is not part of the carrom document; ignored"
            );
            continue;
        }
        let overlay = parse(raw);
        let mut candidate = document.clone();
        merge(&mut candidate[name], overlay.clone());
        match serde_json::from_value::<CarromConfig>(candidate.clone()) {
            Ok(applied) => {
                warn_unknown_fields(name, &overlay, &applied);
                document = candidate;
            }
            Err(error) => tracing::warn!(
                parameter = name,
                %error,
                "remote config parameter does not fit the carrom document; keeping what it would have replaced"
            ),
        }
    }

    for (name, raw) in template.parameters() {
        let Some(flag) = name.strip_prefix(FLAG_PREFIX) else {
            continue;
        };
        let (Some(raw), false) = (raw, flag.is_empty()) else {
            continue;
        };
        // Only an explicit true is true, as chess reads its switches: an empty
        // or garbled value switching a feature on would be the surprise.
        let on = matches!(raw.trim(), "true" | "TRUE" | "True" | "1");
        document["flags"][flag] = Value::Bool(on);
    }

    // A console publish that forgot to bump `config_version` is still a new
    // document, and the client notices documents by their version.
    if template.raw("config_version").is_none()
        && let Some(version) = template
            .version_number()
            .and_then(|v| v.trim().parse::<i64>().ok())
    {
        document["config_version"] = Value::from(version);
    }

    serde_json::from_value(document).unwrap_or(defaults)
}

/// A Remote Config value: JSON if it parses, a plain string otherwise.
fn parse(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.trim().to_owned()))
}

/// Objects merge key by key; anything else replaces what it lands on.
fn merge(base: &mut Value, overlay: Value) {
    match (base, overlay) {
        (Value::Object(base), Value::Object(overlay)) => {
            for (key, value) in overlay {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, overlay) => *base = overlay,
    }
}

/// Says which fields of an applied parameter the server dropped. Every
/// section is `#[serde(default)]`, so `{"refil_to": 5}` applies cleanly and
/// changes nothing, and nothing else would say why.
fn warn_unknown_fields(name: &str, overlay: &Value, applied: &CarromConfig) {
    let Ok(applied) = serde_json::to_value(applied) else {
        return;
    };
    let mut unknown = Vec::new();
    unknown_paths(name, overlay, &applied[name], &mut unknown);
    if !unknown.is_empty() {
        tracing::warn!(
            parameter = name,
            fields = ?unknown,
            "remote config parameter names fields the carrom document does not have"
        );
    }
}

fn unknown_paths(path: &str, overlay: &Value, applied: &Value, out: &mut Vec<String>) {
    let (Value::Object(overlay), Value::Object(applied)) = (overlay, applied) else {
        return;
    };
    for (key, value) in overlay {
        let here = format!("{path}.{key}");
        match applied.get(key) {
            // An explicit null for an optional field is skipped when the
            // document is written back, not unknown.
            None if !value.is_null() => out.push(here),
            Some(inner) => unknown_paths(&here, value, inner, out),
            None => {}
        }
    }
}

/// Builds the service from the environment.
///
/// `CARROM_CONFIG_SOURCE=firebase` reads the service account from
/// `CARROM_FIREBASE_SERVICE_ACCOUNT_FILE` (a path) or
/// `CARROM_FIREBASE_SERVICE_ACCOUNT` (inline JSON). Without a usable account
/// it logs an error and reads the database, rather than starting a server
/// that cannot read its own config. Anything else, or nothing, is the
/// database.
#[must_use]
pub fn from_env(db: PgPool) -> Arc<CarromConfigService> {
    let wanted = std::env::var("CARROM_CONFIG_SOURCE")
        .ok()
        .and_then(|name| Source::parse(&name))
        .unwrap_or(Source::Database);

    if wanted == Source::Firebase {
        match service_account_from(
            "CARROM_FIREBASE_SERVICE_ACCOUNT_FILE",
            "CARROM_FIREBASE_SERVICE_ACCOUNT",
        ) {
            Some(json) => match RemoteConfig::new(&json) {
                Ok(remote) => {
                    tracing::info!(
                        project = remote.project_id(),
                        ttl_seconds = TTL.as_secs(),
                        "carrom configuration from firebase remote config"
                    );
                    return Arc::new(CarromConfigService::firebase(db, remote, TTL));
                }
                Err(error) => tracing::error!(
                    %error,
                    "bad carrom service account; carrom configuration falls back to the database"
                ),
            },
            None => tracing::error!(
                "CARROM_CONFIG_SOURCE=firebase but no usable service account; carrom configuration falls back to the database"
            ),
        }
    }

    tracing::info!("carrom configuration from the database");
    Arc::new(CarromConfigService::new(db, TTL))
}

/// Fetches forever, so a change lands without waiting for a request and says
/// so in the log. Remote Config cannot push to a server, so this is a poll;
/// see `config_source::watch_forever`.
pub async fn watch_forever(service: Arc<CarromConfigService>, every: Duration) {
    let mut tick = tokio::time::interval(every);
    tick.tick().await;
    let first = service.current().await;
    let (mut version, mut etag) = (first.config_version, first.etag());
    loop {
        tick.tick().await;
        let now = service.refresh().await;
        let now_etag = now.etag();
        if now_etag != etag {
            tracing::info!(
                from = version,
                to = now.config_version,
                "carrom configuration changed"
            );
            (version, etag) = (now.config_version, now_etag);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::carrom::config::{RoomCards, flag};

    fn template(parameters: serde_json::Value) -> Template {
        let parameters: serde_json::Map<String, Value> = parameters
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, value)| {
                (
                    name.clone(),
                    serde_json::json!({"defaultValue": {"value": value}}),
                )
            })
            .collect();
        serde_json::from_value(serde_json::json!({ "parameters": parameters })).expect("a template")
    }

    #[test]
    fn an_empty_template_is_the_compiled_in_document() {
        assert_eq!(
            from_template(&template(serde_json::json!({}))),
            CarromConfig::default(),
            "nothing published must mean nothing changed"
        );
    }

    #[test]
    fn flags_default_on_except_iap_and_stake_tables() {
        let config = from_template(&template(serde_json::json!({})));
        for name in [flag::ONLINE, flag::ROOMS, flag::SHOP, flag::REWARDED_ADS] {
            assert!(config.flag(name), "{name}: an absent switch is on");
        }
        assert!(
            !config.flag(flag::IAP),
            "an absent iap switch keeps its compiled-in false: selling coins waits for the store"
        );
        assert!(
            !config.flag(flag::STAKE_TABLES),
            "an absent stake_tables switch keeps its compiled-in false: legal advice first"
        );
    }

    #[test]
    fn a_flag_is_one_boolean_parameter_and_only_an_explicit_true_is_true() {
        let config = from_template(&template(serde_json::json!({
            "flag_rooms": "false",
            "flag_iap": "true",
            "flag_shop": "yes",
            "flag_online": "1",
            "flag_a_newer_clients_feature": "false"
        })));
        assert!(!config.flag(flag::ROOMS));
        assert!(config.flag(flag::IAP), "the console can switch iap on");
        assert!(
            !config.flag(flag::SHOP),
            "`yes` is not true; a garbled switch is off"
        );
        assert!(
            config.flag(flag::ONLINE),
            "`1` is how a console writes true"
        );
        assert!(
            !config.flag("a_newer_clients_feature"),
            "a flag the server has no constant for is still served"
        );
    }

    #[test]
    fn a_partial_object_keeps_the_defaults_it_leaves_out() {
        let config = from_template(&template(serde_json::json!({
            "room_cards": "{\"refill_to\": 6}",
            "economy": "{\"win_coins\": 75}",
            "min_supported_build": "{\"android\": 40}"
        })));
        assert_eq!(
            config.room_cards,
            RoomCards {
                refill_to: 6,
                ..RoomCards::default()
            },
            "one field changed, the other six are the defaults"
        );
        assert_eq!(config.economy.win_coins, 75);
        assert_eq!(
            config.economy.welcome_coins, 500,
            "the economy's other fields stay"
        );
        assert_eq!(config.min_supported_build.android, 40);
        assert_eq!(
            config.min_supported_build.ios,
            CarromConfig::default().min_supported_build.ios,
            "a build floor with one platform keeps the other's"
        );
    }

    #[test]
    fn a_bad_parameter_costs_only_itself() {
        let config = from_template(&template(serde_json::json!({
            "room_cards": "{\"refill_to\": \"ten\"}",
            "turn_seconds": "not a number",
            "economy": "{broken json",
            "matchmaking": "{\"bot_offer_after_seconds\": 45}",
            "flag_rooms": "false"
        })));
        let defaults = CarromConfig::default();
        assert_eq!(
            config.room_cards, defaults.room_cards,
            "a wrongly typed field fails its whole parameter, not the document"
        );
        assert_eq!(config.turn_seconds, defaults.turn_seconds);
        assert_eq!(config.economy, defaults.economy);
        assert_eq!(
            config.matchmaking.bot_offer_after_seconds, 45,
            "the good parameters beside the bad ones still apply"
        );
        assert!(!config.flag(flag::ROOMS));
    }

    #[test]
    fn plain_strings_need_no_quotes() {
        let config = from_template(&template(serde_json::json!({
            "online_aim_guide": "full"
        })));
        assert_eq!(config.online_aim_guide, "full");
        let quoted = from_template(&template(serde_json::json!({
            "online_aim_guide": "\"none\""
        })));
        assert_eq!(quoted.online_aim_guide, "none", "quoted works too");
    }

    #[test]
    fn numbers_and_null_come_through_as_json() {
        let config = from_template(&template(serde_json::json!({
            "config_version": "42",
            "turn_seconds": "25",
            "maintenance": "null",
            "match": "{\"disconnect_grace_seconds\": 90}"
        })));
        assert_eq!(config.config_version, 42);
        assert_eq!(config.turn_seconds, 25);
        assert_eq!(config.maintenance, None, "null is not in maintenance");
        assert_eq!(config.match_rules.disconnect_grace_seconds, 90);
        let down = from_template(&template(serde_json::json!({
            "maintenance": "{\"message\": \"Back at five\"}"
        })));
        assert_eq!(
            down.maintenance.and_then(|m| m.message).as_deref(),
            Some("Back at five")
        );
    }

    #[test]
    fn an_unknown_parameter_is_ignored_rather_than_failing_the_document() {
        let config = from_template(&template(serde_json::json!({
            "config_source": "remote",
            "turn_seconds": "30"
        })));
        assert_eq!(config.turn_seconds, 30);
    }

    #[test]
    fn a_flag_switch_outranks_a_flags_object() {
        let config = from_template(&template(serde_json::json!({
            "flags": "{\"rooms\": true, \"shop\": false}",
            "flag_rooms": "false"
        })));
        assert!(!config.flag(flag::ROOMS), "flag_rooms is the switch");
        assert!(
            !config.flag(flag::SHOP),
            "the object still applies where no switch says otherwise"
        );
    }

    #[test]
    fn a_publish_without_a_config_version_takes_the_consoles_version_number() {
        let template: Template = serde_json::from_value(serde_json::json!({
            "parameters": {"turn_seconds": {"defaultValue": {"value": "30"}}},
            "version": {"versionNumber": "17"}
        }))
        .unwrap();
        assert_eq!(
            from_template(&template).config_version,
            17,
            "every publish must look new to a client that compares versions"
        );
    }

    #[test]
    fn the_shipped_template_holds_every_parameter_with_todays_defaults() {
        // infra/carrom/remoteconfig.template.json is what the console starts
        // from. Read back, it must be the compiled-in document exactly, and it
        // must name every top-level key and every flag.
        let raw = include_str!("../../../../infra/carrom/remoteconfig.template.json");
        let shipped: Template = serde_json::from_str(raw).expect("the template is valid JSON");
        assert_eq!(
            from_template(&shipped),
            CarromConfig::default(),
            "publishing the template as shipped must change nothing"
        );

        let document = serde_json::to_value(CarromConfig::default()).unwrap();
        let names: Vec<&str> = shipped.parameters().map(|(name, _)| name).collect();
        for key in document.as_object().unwrap().keys() {
            if key == "flags" {
                continue;
            }
            assert!(names.contains(&key.as_str()), "the template lacks `{key}`");
        }
        for name in flag::ALL {
            assert!(
                names.contains(&format!("flag_{name}").as_str()),
                "the template lacks flag_{name}"
            );
        }
        let described: serde_json::Value = serde_json::from_str(raw).unwrap();
        for (name, parameter) in described["parameters"].as_object().unwrap() {
            let description = parameter["description"].as_str().unwrap_or_default();
            assert!(
                !description.is_empty() && description.chars().count() <= 256,
                "{name}: every parameter is described, within Remote Config's 256 characters"
            );
        }
    }
}
