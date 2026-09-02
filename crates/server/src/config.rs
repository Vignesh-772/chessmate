//! The document served by `GET /v1/app-config`.
//!
//! This is the layer that steers an app we do not control: the client is
//! open source (ADR 0005), so anything that must not be tampered with lives
//! here and is enforced server-side. The in-app popup is UX; the server is
//! enforcement.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Which store build is asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Ios,
}

impl Platform {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "android" => Some(Platform::Android),
            "ios" => Some(Platform::Ios),
            _ => None,
        }
    }
}

/// Per-platform build numbers.
///
/// Monotonic integers, never version strings. Comparing `"1.10.0"` against
/// `"1.9.0"` lexically is a classic outage and this type makes it impossible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildFloor {
    pub android: u32,
    pub ios: u32,
}

impl BuildFloor {
    #[must_use]
    pub fn for_platform(self, platform: Platform) -> u32 {
        match platform {
            Platform::Android => self.android,
            Platform::Ios => self.ios,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateMode {
    None,
    Optional,
    Forced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePrompt {
    pub mode: UpdateMode,
    pub title: String,
    pub body: String,
    pub nag_interval_hours: u32,
    pub max_nags: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Maintenance {
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta: Option<String>,
}

/// Every feature that can be switched off, by name.
///
/// Named constants rather than string literals at each call site, because a
/// kill switch that silently does nothing when somebody types `tournament`
/// instead of `tournaments` is worse than no kill switch: it reports success
/// and changes nothing. The client has the same list.
///
/// Adding one here is not enough on its own. A flag is only a kill switch if
/// the feature's own endpoint refuses when it is off — see `require_flag` —
/// because an old or hostile client will simply ignore the document.
pub mod flag {
    /// Matchmade rated games.
    pub const ONLINE: &str = "online";
    /// Private rooms by code.
    pub const ROOMS: &str = "rooms";
    /// Arena tournaments.
    pub const TOURNAMENTS: &str = "tournaments";
    /// The rating board.
    pub const LEADERBOARD: &str = "leaderboard";
    /// Player-to-player audio.
    pub const VOICE: &str = "voice";
    /// Whether finished games move ratings.
    pub const RATINGS: &str = "ratings";
    /// Uploading games played offline.
    pub const GAME_SYNC: &str = "game_sync";
    /// Push notifications.
    pub const PUSH: &str = "push";
    /// The puzzle trainer.
    pub const PUZZLES: &str = "puzzles";
    /// The how-to-play course.
    pub const TUTORIAL: &str = "tutorial";
    /// Post-game review.
    pub const ANALYSIS: &str = "analysis";
    /// Two players on one phone.
    pub const HOT_SEAT: &str = "hot_seat";
    /// Playing the computer offline.
    pub const OFFLINE: &str = "offline";
    /// The evaluation bar beside the board.
    pub const EVAL_BAR: &str = "eval_bar";

    pub const ALL: [&str; 14] = [
        ONLINE,
        ROOMS,
        TOURNAMENTS,
        LEADERBOARD,
        VOICE,
        RATINGS,
        GAME_SYNC,
        PUSH,
        PUZZLES,
        TUTORIAL,
        ANALYSIS,
        HOT_SEAT,
        OFFLINE,
        EVAL_BAR,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    pub config_version: i64,
    pub min_supported_build: BuildFloor,
    pub latest_build: BuildFloor,
    pub update: UpdatePrompt,
    pub maintenance: Maintenance,
    /// Kill switches. A feature being off here must also be refused by its own
    /// endpoint — a flag the client can ignore is not a kill switch.
    pub flags: BTreeMap<String, bool>,
    pub time_controls: Vec<String>,
    /// The difficulty ladder, so it can be rebalanced from telemetry without a
    /// release. Opaque here: the client owns its shape.
    pub difficulty: serde_json::Value,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_version: 1,
            // Floors start at zero. Raising them is a deliberate act performed
            // AFTER a build is live in both stores — see the release runbook.
            min_supported_build: BuildFloor { android: 0, ios: 0 },
            latest_build: BuildFloor { android: 1, ios: 1 },
            update: UpdatePrompt {
                mode: UpdateMode::None,
                title: String::new(),
                body: String::new(),
                nag_interval_hours: 72,
                max_nags: 3,
            },
            maintenance: Maintenance {
                active: false,
                message: None,
                eta: None,
            },
            flags: BTreeMap::from(flag::ALL.map(|name| (name.to_owned(), true))),
            time_controls: ["1+0", "3+2", "5+0", "10+0", "15+10"]
                .map(str::to_owned)
                .to_vec(),
            difficulty: serde_json::Value::Null,
        }
    }
}

impl AppConfig {
    /// A stable ETag for this document, so an unchanged config costs a 304 and
    /// not a payload.
    #[must_use]
    pub fn etag(&self) -> String {
        let body = serde_json::to_vec(self).unwrap_or_default();
        format!("\"{:x}\"", Sha256::digest(&body))
    }

    #[must_use]
    pub fn flag(&self, name: &str) -> bool {
        // Unknown flags are ON. A client that knows about a feature the server
        // has never heard of is a NEWER client, and defaulting it off would
        // break the newest release every time config lags a deploy.
        self.flags.get(name).copied().unwrap_or(true)
    }
}

/// What the server tells a particular build it may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Allowed,
    /// Below the floor. The client must update; the server will refuse it.
    UpdateRequired,
    /// The service is deliberately down.
    Maintenance,
}

/// Decides whether a build may talk to us.
///
/// This is the enforcement half of the version gate. The client shows a
/// blocking screen from the same numbers, but a forked or stale client can
/// ignore that; it cannot ignore being refused.
#[must_use]
pub fn gate(config: &AppConfig, platform: Platform, build: u32) -> Gate {
    if build < config.min_supported_build.for_platform(platform) {
        return Gate::UpdateRequired;
    }
    if config.maintenance.active {
        return Gate::Maintenance;
    }
    Gate::Allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with_floor(android: u32, ios: u32) -> AppConfig {
        AppConfig {
            min_supported_build: BuildFloor { android, ios },
            ..Default::default()
        }
    }

    #[test]
    fn a_build_below_the_floor_is_refused() {
        let config = config_with_floor(1420, 1418);
        assert_eq!(gate(&config, Platform::Android, 1419), Gate::UpdateRequired);
        assert_eq!(gate(&config, Platform::Android, 1420), Gate::Allowed);
        assert_eq!(gate(&config, Platform::Android, 9999), Gate::Allowed);
    }

    #[test]
    fn the_floors_are_independent_per_platform() {
        // iOS review lag means Android is routinely ahead. A single shared
        // floor would either strand Android users or let stale iOS ones in.
        let config = config_with_floor(1420, 1000);
        assert_eq!(gate(&config, Platform::Ios, 1100), Gate::Allowed);
        assert_eq!(gate(&config, Platform::Android, 1100), Gate::UpdateRequired);
    }

    #[test]
    fn maintenance_does_not_hide_a_required_update() {
        // A client too old to speak to us gets told to update even during
        // maintenance, because the update is what it needs either way.
        let config = AppConfig {
            min_supported_build: BuildFloor {
                android: 100,
                ios: 100,
            },
            maintenance: Maintenance {
                active: true,
                message: Some("Back at 09:00".into()),
                eta: None,
            },
            ..Default::default()
        };
        assert_eq!(gate(&config, Platform::Android, 50), Gate::UpdateRequired);
        assert_eq!(gate(&config, Platform::Android, 150), Gate::Maintenance);
    }

    #[test]
    fn an_unknown_flag_defaults_on() {
        // A client asking about a flag the server has not heard of is a newer
        // client. Defaulting off would break every release until config caught up.
        let config = AppConfig::default();
        assert!(config.flag("something_shipped_today"));
        assert!(config.flag("voice"));
    }

    #[test]
    fn a_flag_that_is_off_stays_off() {
        let mut config = AppConfig::default();
        config.flags.insert("voice".to_owned(), false);
        assert!(!config.flag("voice"));
    }

    #[test]
    fn the_etag_changes_only_when_the_document_does() {
        let config = AppConfig::default();
        let before = config.etag();
        assert_eq!(before, AppConfig::default().etag());

        let mut changed = AppConfig::default();
        changed.flags.insert("ranked".to_owned(), false);
        assert_ne!(before, changed.etag());
    }

    #[test]
    fn the_document_round_trips_through_json() {
        let config = AppConfig::default();
        let json = serde_json::to_string(&config).unwrap();
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(config, back);
    }

    #[test]
    fn platform_parsing_is_case_insensitive_and_closed() {
        assert_eq!(Platform::parse("android"), Some(Platform::Android));
        assert_eq!(Platform::parse("iOS"), Some(Platform::Ios));
        assert_eq!(Platform::parse("web"), None);
    }

    #[test]
    fn defaults_let_every_build_in() {
        // A fresh database must not lock out the app that is about to be built
        // against it.
        let config = AppConfig::default();
        assert_eq!(gate(&config, Platform::Android, 0), Gate::Allowed);
        assert_eq!(gate(&config, Platform::Ios, 0), Gate::Allowed);
    }
}
