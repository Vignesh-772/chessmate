//! The document served by `GET /carrom/v1/app-config`.
//!
//! Same rules as chess's (ADR 0009): unknown flags are on, a flag is enforced
//! by its own endpoint, failing to read the source fails open, and the build
//! floor is enforced by the server rather than trusted to the client. The
//! shape is carrom's own, as `docs/api.md` in the carrom repository gives it.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::RwLock;

use crate::config::{BuildFloor, Platform, UpdateMode};

/// Every carrom feature that can be switched off. The Unity client has the
/// same list.
pub mod flag {
    /// Quick match against other players.
    pub const ONLINE: &str = "online";
    /// Private rooms by code.
    pub const ROOMS: &str = "rooms";
    /// Spending coins on cosmetics and room cards.
    pub const SHOP: &str = "shop";
    /// Real-money purchases through the store.
    pub const IAP: &str = "iap";
    /// Watching an ad for a reward.
    pub const REWARDED_ADS: &str = "rewarded_ads";
    /// Tables with a coin stake. Not built yet, which is why its default is an
    /// explicit `false`: absent would mean on.
    pub const STAKE_TABLES: &str = "stake_tables";

    pub const ALL: [&str; 6] = [ONLINE, ROOMS, SHOP, IAP, REWARDED_ADS, STAKE_TABLES];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePolicy {
    pub mode: UpdateMode,
    pub nag_interval_hours: u32,
    pub max_nags: u32,
}

/// Present means the service is down on purpose; `null` means it is not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Maintenance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta: Option<String>,
}

/// Every amount the economy pays out, served so it can be tuned without a
/// release. The server reads these, not the client, when it pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Economy {
    /// No longer paid from here: the daily claim pays carrom-core's 7-day
    /// calendar. Still served, for builds that show it; keep it equal to
    /// the calendar's first day.
    pub daily_coins: i64,
    pub daily_room_cards: i64,
    pub win_coins: i64,
    pub win_coins_daily_cap: i64,
    pub ad_coins: i64,
    pub ad_room_cards: i64,
    pub ad_daily_cap: i64,
}

impl Default for Economy {
    fn default() -> Self {
        Self {
            daily_coins: 100,
            daily_room_cards: 1,
            win_coins: 50,
            win_coins_daily_cap: 500,
            ad_coins: 50,
            ad_room_cards: 1,
            ad_daily_cap: 10,
        }
    }
}

/// `#[serde(default)]` on the whole document: a field missing from a stored
/// document falls back to its compiled-in default rather than failing the
/// read, so one omission costs that field and not the config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CarromConfig {
    pub config_version: i64,
    pub min_supported_build: BuildFloor,
    pub latest_build: BuildFloor,
    pub update: UpdatePolicy,
    pub maintenance: Option<Maintenance>,
    pub flags: BTreeMap<String, bool>,
    pub turn_seconds: u32,
    /// How much of the aim line an online player sees: "none" | "short" | "full".
    /// Opaque to the server; the client owns its meaning.
    pub online_aim_guide: String,
    pub economy: Economy,
}

impl Default for CarromConfig {
    fn default() -> Self {
        Self {
            config_version: 1,
            min_supported_build: BuildFloor { android: 1, ios: 1 },
            latest_build: BuildFloor {
                android: 12,
                ios: 0,
            },
            update: UpdatePolicy {
                mode: UpdateMode::None,
                nag_interval_hours: 24,
                max_nags: 3,
            },
            maintenance: None,
            flags: flag::ALL
                .iter()
                // Stake tables are not built; selling coins for money stays off
                // until the store opens (owner, 3 October 2026). Unknown flags
                // count as on, so both are written out as false.
                .map(|&name| {
                    (
                        name.to_owned(),
                        name != flag::STAKE_TABLES && name != flag::IAP,
                    )
                })
                .collect(),
            turn_seconds: 20,
            online_aim_guide: "short".to_owned(),
            economy: Economy::default(),
        }
    }
}

/// What the server tells a particular build it may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Allowed,
    UpdateRequired,
    Maintenance,
}

impl CarromConfig {
    #[must_use]
    pub fn flag(&self, name: &str) -> bool {
        // Unknown means on: a client asking about a flag the server has never
        // heard of is a newer client.
        self.flags.get(name).copied().unwrap_or(true)
    }

    #[must_use]
    pub fn etag(&self) -> String {
        let body = serde_json::to_vec(self).unwrap_or_default();
        format!("\"{:x}\"", Sha256::digest(&body))
    }

    /// Whether a build may talk to us. An update outranks maintenance: a build
    /// too old to use the service needs the update either way.
    #[must_use]
    pub fn gate(&self, platform: Platform, build: u32) -> Gate {
        if build < self.min_supported_build.for_platform(platform) {
            Gate::UpdateRequired
        } else if self.maintenance.is_some() {
            Gate::Maintenance
        } else {
            Gate::Allowed
        }
    }

    /// The turn clock, in milliseconds, clamped to something playable. A typo
    /// of 0 or 2000 in the console must not produce an unplayable game.
    #[must_use]
    pub fn turn_ms(&self) -> u64 {
        u64::from(self.turn_seconds.clamp(5, 120)) * 1000
    }
}

struct Cached {
    document: CarromConfig,
    fetched_at: Instant,
}

/// The carrom document, cached in front of the carrom database's `app_config`.
///
/// Database only: Remote Config is chess's operator console, and carrom has no
/// Firebase project yet. Adding one is `config_source`'s pattern again.
pub struct CarromConfigService {
    db: PgPool,
    cache: RwLock<Option<Cached>>,
    ttl: Duration,
}

impl CarromConfigService {
    #[must_use]
    pub fn new(db: PgPool, ttl: Duration) -> Self {
        Self {
            db,
            cache: RwLock::new(None),
            ttl,
        }
    }

    /// Never fails: an unreadable source serves the last good document, or the
    /// defaults. A configuration outage must not switch the game off.
    pub async fn current(&self) -> CarromConfig {
        if let Some(cached) = self.cache.read().await.as_ref()
            && cached.fetched_at.elapsed() < self.ttl
        {
            return cached.document.clone();
        }
        let fetched = crate::store::load_document::<CarromConfig>(&self.db).await;
        let mut cache = self.cache.write().await;
        match fetched {
            Ok(document) => {
                *cache = Some(Cached {
                    document: document.clone(),
                    fetched_at: Instant::now(),
                });
                document
            }
            Err(error) => {
                tracing::warn!(%error, "carrom config unreadable; serving the last good copy");
                cache
                    .as_ref()
                    .map_or_else(CarromConfig::default, |c| c.document.clone())
            }
        }
    }

    /// Replaces the document, bumping its version, and drops the cache so the
    /// write is visible on this server at once.
    ///
    /// # Errors
    /// If the database write fails.
    pub async fn save(
        &self,
        document: &CarromConfig,
    ) -> Result<CarromConfig, crate::store::StoreError> {
        let mut next = document.clone();
        next.config_version = document.config_version + 1;
        crate::store::save_document(&self.db, next.config_version, &next).await?;
        *self.cache.write().await = None;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_documented_ones() {
        let json = serde_json::to_value(CarromConfig::default()).unwrap();
        assert_eq!(json["turn_seconds"], 20, "api.md: a 20 s turn");
        assert_eq!(json["online_aim_guide"], "short");
        assert_eq!(
            json["maintenance"],
            serde_json::Value::Null,
            "no maintenance is null, not an object"
        );
        assert_eq!(json["economy"]["win_coins_daily_cap"], 500);
        assert_eq!(json["update"]["nag_interval_hours"], 24);
        for on in ["online", "rooms", "shop", "rewarded_ads"] {
            assert_eq!(json["flags"][on], true, "{on} ships on");
        }
        assert_eq!(
            json["flags"]["iap"], false,
            "buying coins with money ships off until the store opens"
        );
    }

    #[test]
    fn stake_tables_ship_explicitly_off() {
        // Unknown flags are on, so a feature that must start off has to say so.
        let config = CarromConfig::default();
        assert!(
            !config.flag(flag::STAKE_TABLES),
            "stake tables are not built; an absent flag would have switched them on"
        );
        assert!(
            config.flag("something_a_newer_client_knows"),
            "unknown flags are on"
        );
    }

    #[test]
    fn a_stored_document_missing_a_field_keeps_the_rest() {
        let stored = serde_json::json!({"config_version": 7, "turn_seconds": 25});
        let config: CarromConfig = serde_json::from_value(stored).unwrap();
        assert_eq!(config.config_version, 7);
        assert_eq!(config.turn_seconds, 25);
        assert_eq!(
            config.economy,
            Economy::default(),
            "an omitted section falls back to its defaults instead of failing the document"
        );
    }

    #[test]
    fn a_build_below_the_floor_needs_an_update_even_in_maintenance() {
        let config = CarromConfig {
            min_supported_build: BuildFloor {
                android: 10,
                ios: 10,
            },
            maintenance: Some(Maintenance::default()),
            ..CarromConfig::default()
        };
        assert_eq!(config.gate(Platform::Android, 9), Gate::UpdateRequired);
        assert_eq!(config.gate(Platform::Android, 10), Gate::Maintenance);
    }

    #[test]
    fn a_silly_turn_clock_is_clamped_to_a_playable_one() {
        let zero = CarromConfig {
            turn_seconds: 0,
            ..CarromConfig::default()
        };
        assert_eq!(
            zero.turn_ms(),
            5_000,
            "0 s would time out every turn before it starts"
        );
        assert_eq!(CarromConfig::default().turn_ms(), 20_000);
    }
}
