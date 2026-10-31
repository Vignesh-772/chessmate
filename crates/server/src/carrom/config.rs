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

use super::hub::Timing;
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
    /// Voice chat in friendly rooms: the kill switch for every token.
    pub const VOICE: &str = "voice";
    /// Link codes (carrom-guys ADR 0008): off, every `/auth/link-code` route
    /// answers `403 feature_disabled`. Unknown counts as on, so a document
    /// saved before the flag existed keeps them on.
    pub const LINK_CODES: &str = "link_codes";
    /// Tournament rooms (carrom-guys docs/api.md, "Tournament rooms"). Off,
    /// creating or joining one answers `403 feature_disabled` and a start is
    /// refused; one already running plays to its end. Unknown counts as on
    /// here, so the live document must say `false` before this server ships
    /// (the app reads an absent one as off).
    pub const TOURNAMENTS: &str = "tournaments";

    pub const ALL: [&str; 9] = [
        ONLINE,
        ROOMS,
        SHOP,
        IAP,
        REWARDED_ADS,
        STAKE_TABLES,
        VOICE,
        LINK_CODES,
        TOURNAMENTS,
    ];

    /// The flags a fresh document writes as `false`: features that must start
    /// off, which an absent flag would switch on.
    pub const OFF_BY_DEFAULT: [&str; 3] = [STAKE_TABLES, IAP, TOURNAMENTS];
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
    /// Coins a brand-new account starts with (the owner's rule of 3 October
    /// 2026). Paid once per account and once per device.
    pub welcome_coins: i64,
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
            welcome_coins: 500,
        }
    }
}

impl Economy {
    /// The welcome, never negative: a stray minus in the console would open
    /// every new account in debt, which the wallet's CHECK refuses, failing
    /// the welcome outright.
    #[must_use]
    pub fn welcome_coins(&self) -> i64 {
        self.welcome_coins.clamp(0, MAX_GRANT_COINS)
    }
}

/// The most coins one configured grant may be. Far above any real amount; it
/// exists so a typo with extra zeros cannot mint a fortune.
const MAX_GRANT_COINS: i64 = 1_000_000;

/// The most free room cards any configured number may give or reach. Same
/// reason as [`MAX_GRANT_COINS`].
pub const MAX_FREE_CARDS: i64 = 1_000;

/// A week: the longest refill period that is still a refill rather than a
/// typo. It also keeps `refill_minutes` far inside what chrono can add to a
/// date, which panics rather than saturating.
pub const MAX_REFILL_MINUTES: i64 = 7 * 24 * 60;

/// Room cards: what a private-room match costs its host, what one costs in
/// the shop, and the free refill (the contract of 3 October 2026, §2).
///
/// The owner's rule for the refill is "only when a player has none left, and
/// up to 10 at most". Served raw, as written; [`RoomCards::sane`] is what the
/// server acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomCards {
    /// The refill clock runs only while a player holds fewer than this.
    /// 1 means only at zero.
    pub refill_when_below: i64,
    /// The free refill never lifts a wallet above this.
    pub refill_to: i64,
    /// Cards credited per tick, never past `refill_to`.
    pub refill_step: i64,
    /// Time from the clock starting to each tick. 0 credits at once.
    pub refill_minutes: i64,
    /// The shop price of one card, which `/catalog` serves too.
    pub price_coins: i64,
    /// The most cards one shop request may buy. A typo of 10 000 should be
    /// refused, not answered with a very large bill.
    pub max_per_purchase: i64,
    /// Cards a brand-new account starts with.
    pub welcome: i64,
}

impl Default for RoomCards {
    fn default() -> Self {
        Self {
            refill_when_below: 1,
            refill_to: 10,
            refill_step: 10,
            refill_minutes: 30,
            price_coins: 100,
            max_per_purchase: 50,
            welcome: 10,
        }
    }
}

impl RoomCards {
    /// Every value pulled into a range the economy survives. A negative
    /// number becomes 0 (a negative price would pay the buyer, a negative
    /// step would take cards away), and nothing free exceeds
    /// [`MAX_FREE_CARDS`].
    #[must_use]
    pub fn sane(self) -> Self {
        Self {
            refill_when_below: self.refill_when_below.clamp(0, MAX_FREE_CARDS),
            refill_to: self.refill_to.clamp(0, MAX_FREE_CARDS),
            refill_step: self.refill_step.clamp(0, MAX_FREE_CARDS),
            refill_minutes: self.refill_minutes.clamp(0, MAX_REFILL_MINUTES),
            price_coins: self.price_coins.clamp(0, MAX_GRANT_COINS),
            // At least one, or the shop would refuse every card purchase and
            // it would read as a client bug.
            max_per_purchase: self.max_per_purchase.clamp(1, MAX_FREE_CARDS),
            welcome: self.welcome.clamp(0, MAX_FREE_CARDS),
        }
    }
}

/// Quick match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Matchmaking {
    /// How long a player waits alone in a queue before `offer_bot_game`.
    pub bot_offer_after_seconds: u32,
}

impl Default for Matchmaking {
    fn default() -> Self {
        Self {
            bot_offer_after_seconds: 30,
        }
    }
}

/// The rules of a running online match that are policy rather than carrom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchRules {
    /// How long a dropped player has to come back before they forfeit.
    pub disconnect_grace_seconds: u32,
    /// Turns in a row run out before a player forfeits.
    pub timeouts_to_forfeit: u32,
}

impl Default for MatchRules {
    fn default() -> Self {
        Self {
            disconnect_grace_seconds: 60,
            timeouts_to_forfeit: 3,
        }
    }
}

/// Private rooms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rooms {
    /// How long a room stays open after it was made or one of its games last
    /// started or ended. A room with a game in play never expires.
    pub idle_minutes: u32,
}

impl Default for Rooms {
    fn default() -> Self {
        Self { idle_minutes: 120 }
    }
}

/// Tournament rooms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tournaments {
    /// How long a tournament match's ready gate stays open.
    pub ready_seconds: u32,
}

impl Default for Tournaments {
    fn default() -> Self {
        Self { ready_seconds: 60 }
    }
}

/// Rewarded ads (the server half of the carrom repository's ADR 0005).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ads {
    /// The owner's rewarded ad unit ids, as AdMob shows them
    /// (`ca-app-pub-…/1234567890`) or as the number after the slash, which is
    /// what a callback's `ad_unit` carries. A callback from any other unit
    /// is not credited: AdMob signs every publisher's callbacks with the same
    /// keys, so a valid signature alone does not say the ad was ours. Empty
    /// credits any unit, with a warning in the log, so rewards keep working
    /// until the owner lists them.
    pub rewarded_ad_units: Vec<String>,
}

/// Whether a callback's ad unit is one of ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdUnit {
    Ours,
    NotOurs,
    /// No units are listed, so none can be told apart.
    Unchecked,
}

impl Ads {
    #[must_use]
    pub fn check(&self, ad_unit: Option<&str>) -> AdUnit {
        // `ca-app-pub-…/N` and `N` name the same unit.
        let number = |unit: &str| {
            unit.trim()
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let ours: Vec<String> = self
            .rewarded_ad_units
            .iter()
            .map(|u| number(u))
            .filter(|u| !u.is_empty())
            .collect();
        if ours.is_empty() {
            return AdUnit::Unchecked;
        }
        match ad_unit.map(number) {
            Some(unit) if ours.contains(&unit) => AdUnit::Ours,
            _ => AdUnit::NotOurs,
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
    pub room_cards: RoomCards,
    pub matchmaking: Matchmaking,
    #[serde(rename = "match")]
    pub match_rules: MatchRules,
    pub rooms: Rooms,
    pub ads: Ads,
    pub tournaments: Tournaments,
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
                // until the store opens (owner, 3 October 2026); tournaments
                // open when the owner says. Unknown flags count as on, so each
                // is written out as false.
                .map(|&name| (name.to_owned(), !flag::OFF_BY_DEFAULT.contains(&name)))
                .collect(),
            turn_seconds: 20,
            online_aim_guide: "short".to_owned(),
            economy: Economy::default(),
            room_cards: RoomCards::default(),
            matchmaking: Matchmaking::default(),
            match_rules: MatchRules::default(),
            rooms: Rooms::default(),
            ads: Ads::default(),
            tournaments: Tournaments::default(),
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

    /// The hub's clocks, each clamped to something playable. A grace of 0
    /// would forfeit anyone whose phone changed networks mid-turn, and a
    /// forfeit after 0 timeouts would end every game at its first turn.
    #[must_use]
    pub fn timing(&self) -> Timing {
        let grace = self.match_rules.disconnect_grace_seconds.clamp(10, 600);
        let bot_offer = self.matchmaking.bot_offer_after_seconds.clamp(5, 600);
        let timeouts = self.match_rules.timeouts_to_forfeit.clamp(1, 10);
        // A gate too short to reach from a result screen, or so long that a
        // round waits minutes on someone who has gone, is a typo.
        let ready = self.tournaments.ready_seconds.clamp(15, 300);
        Timing {
            turn_ms: self.turn_ms(),
            grace_ms: u64::from(grace) * 1000,
            bot_offer_ms: u64::from(bot_offer) * 1000,
            max_timeouts: u8::try_from(timeouts).unwrap_or(3),
            tournament_ready_ms: u64::from(ready) * 1000,
            ..Timing::default()
        }
    }

    /// How long a room stays open without a game starting or ending in it,
    /// clamped so a typo neither closes rooms before anyone can join nor
    /// leaves dead ones open for weeks.
    #[must_use]
    pub fn room_ttl(&self) -> chrono::Duration {
        chrono::Duration::minutes(i64::from(self.rooms.idle_minutes.clamp(10, 24 * 60)))
    }
}

struct Cached {
    document: CarromConfig,
    /// Until when this copy is served without asking the source again.
    fresh_until: Instant,
}

/// How long a failed read waits before the next attempt. Without it every
/// request (and the caretaker, every second) re-asks an unreachable database,
/// piling connection attempts onto whatever made it unreachable.
const RETRY_AFTER: Duration = Duration::from_secs(15);

/// The carrom document, cached in front of the carrom database's `app_config`.
///
/// Database only, by the owner's call (4 October 2026): Firebase Remote Config
/// is for the app's own settings, and the rules the server plays by live here,
/// edited from the admin dashboard (`PUT /admin/config`).
pub struct CarromConfigService {
    db: PgPool,
    cache: RwLock<Option<Cached>>,
    /// One read of the database at a time; callers that arrive meanwhile wait
    /// and take its result.
    refreshing: tokio::sync::Mutex<()>,
    ttl: Duration,
}

impl CarromConfigService {
    #[must_use]
    pub fn new(db: PgPool, ttl: Duration) -> Self {
        Self {
            db,
            cache: RwLock::new(None),
            refreshing: tokio::sync::Mutex::new(()),
            ttl,
        }
    }

    /// Never fails: an unreadable database serves the last good document, or
    /// the defaults. A configuration outage must not switch the game off.
    pub async fn current(&self) -> CarromConfig {
        if let Some(document) = self.fresh().await {
            return document;
        }
        let _one_at_a_time = self.refreshing.lock().await;
        // Whoever held the lock may have just refreshed.
        if let Some(document) = self.fresh().await {
            return document;
        }
        self.fetch_and_keep().await
    }

    async fn fresh(&self) -> Option<CarromConfig> {
        self.cache
            .read()
            .await
            .as_ref()
            .filter(|cached| Instant::now() < cached.fresh_until)
            .map(|cached| cached.document.clone())
    }

    /// Reads regardless of the cache, and keeps what it gets. A failure keeps
    /// the stale copy (or the defaults) for [`RETRY_AFTER`], so an outage costs
    /// one attempt per interval, not one per request.
    async fn fetch_and_keep(&self) -> CarromConfig {
        let fetched = crate::store::load_document::<CarromConfig>(&self.db).await;
        let mut cache = self.cache.write().await;
        let (document, keep_for) = match fetched {
            Ok(document) => (document, self.ttl),
            Err(error) => {
                tracing::warn!(%error, "carrom config unreadable; serving the last good copy");
                let stale = cache
                    .as_ref()
                    .map_or_else(CarromConfig::default, |c| c.document.clone());
                (stale, RETRY_AFTER.min(self.ttl))
            }
        };
        *cache = Some(Cached {
            document: document.clone(),
            fresh_until: Instant::now() + keep_for,
        });
        document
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
        assert_eq!(
            json["ads"]["rewarded_ad_units"],
            serde_json::json!([]),
            "no units until the owner lists them, which credits any unit"
        );
    }

    #[test]
    fn an_ad_unit_is_ours_only_when_listed_and_an_empty_list_checks_nothing() {
        let ads = Ads {
            rewarded_ad_units: vec![
                "ca-app-pub-3940256099942544/5224354917".to_owned(),
                " 1033173712 ".to_owned(),
            ],
        };
        assert_eq!(
            ads.check(Some("5224354917")),
            AdUnit::Ours,
            "a callback's ad_unit is the number after the slash of AdMob's id"
        );
        assert_eq!(ads.check(Some("1033173712")), AdUnit::Ours);
        assert_eq!(
            ads.check(Some("ca-app-pub-1/5224354917")),
            AdUnit::Ours,
            "either spelling names the same unit"
        );
        assert_eq!(
            ads.check(Some("9999999999")),
            AdUnit::NotOurs,
            "another publisher's unit, signed by Google all the same"
        );
        assert_eq!(
            ads.check(None),
            AdUnit::NotOurs,
            "a callback naming no unit"
        );
        assert_eq!(
            Ads::default().check(Some("9999999999")),
            AdUnit::Unchecked,
            "an empty list must not stop rewards before the owner fills it in"
        );
        assert_eq!(
            Ads {
                rewarded_ad_units: vec![" ".to_owned()]
            }
            .check(Some("1")),
            AdUnit::Unchecked,
            "a blank entry lists nothing"
        );
    }

    #[test]
    fn the_moved_constants_default_to_the_values_they_had_when_compiled_in() {
        // Each of these was a constant before it was configuration. Moving it
        // must not change the game for anyone until somebody edits it.
        let json = serde_json::to_value(CarromConfig::default()).unwrap();
        assert_eq!(
            json["economy"]["welcome_coins"], 500,
            "progress::WELCOME_COINS"
        );
        assert_eq!(
            json["room_cards"]["welcome"], 10,
            "progress::WELCOME_ROOM_CARDS"
        );
        assert_eq!(
            json["room_cards"]["price_coins"], 100,
            "catalog::ROOM_CARD_PRICE_COINS"
        );
        assert_eq!(
            json["room_cards"]["max_per_purchase"], 50,
            "catalog::MAX_ROOM_CARDS_PER_PURCHASE"
        );
        assert_eq!(json["matchmaking"]["bot_offer_after_seconds"], 30);
        assert_eq!(json["match"]["disconnect_grace_seconds"], 60);
        assert_eq!(json["match"]["timeouts_to_forfeit"], 3);
        assert_eq!(json["rooms"]["idle_minutes"], 120, "rooms::ROOM_TTL");
        assert_eq!(
            CarromConfig::default().timing(),
            Timing::default(),
            "the hub's compiled-in clocks and the config's defaults are the same clocks"
        );
        assert_eq!(
            CarromConfig::default().room_ttl(),
            chrono::Duration::hours(2)
        );
    }

    #[test]
    fn the_room_card_section_has_the_contracts_names_and_the_owners_refill() {
        // The Unity client reads these names (contract of 3 October 2026, §2).
        let json = serde_json::to_value(CarromConfig::default()).unwrap();
        assert_eq!(
            json["room_cards"],
            serde_json::json!({
                "refill_when_below": 1,
                "refill_to": 10,
                "refill_step": 10,
                "refill_minutes": 30,
                "price_coins": 100,
                "max_per_purchase": 50,
                "welcome": 10
            }),
            "the owner's rule: a refill only at zero, up to 10, in one step after 30 minutes"
        );
    }

    #[test]
    fn a_silly_room_card_section_is_clamped_to_one_the_economy_survives() {
        let silly = RoomCards {
            refill_when_below: -1,
            refill_to: 1_000_000,
            refill_step: -3,
            refill_minutes: -30,
            price_coins: -100,
            max_per_purchase: 0,
            welcome: -10,
        }
        .sane();
        assert_eq!(
            silly,
            RoomCards {
                refill_when_below: 0,
                refill_to: MAX_FREE_CARDS,
                refill_step: 0,
                refill_minutes: 0,
                price_coins: 0,
                max_per_purchase: 1,
                welcome: 0,
            },
            "negative is 0 (a negative price would pay the buyer), and free cards have a ceiling"
        );
        let generous = Economy {
            welcome_coins: -5,
            ..Economy::default()
        };
        assert_eq!(
            generous.welcome_coins(),
            0,
            "a negative welcome would put new accounts in debt"
        );
    }

    #[test]
    fn silly_match_clocks_are_clamped_to_playable_ones() {
        let silly = CarromConfig {
            matchmaking: Matchmaking {
                bot_offer_after_seconds: 0,
            },
            match_rules: MatchRules {
                disconnect_grace_seconds: 0,
                timeouts_to_forfeit: 0,
            },
            rooms: Rooms { idle_minutes: 0 },
            ..CarromConfig::default()
        };
        let timing = silly.timing();
        assert_eq!(
            timing.grace_ms, 10_000,
            "no grace would forfeit a phone that changed networks"
        );
        assert_eq!(
            timing.max_timeouts, 1,
            "0 timeouts to forfeit would end every game at its first turn"
        );
        assert_eq!(timing.bot_offer_ms, 5_000);
        assert_eq!(
            silly.room_ttl(),
            chrono::Duration::minutes(10),
            "a room must stay open long enough to share its code"
        );
        let huge = CarromConfig {
            match_rules: MatchRules {
                disconnect_grace_seconds: u32::MAX,
                timeouts_to_forfeit: u32::MAX,
            },
            ..CarromConfig::default()
        };
        assert_eq!(huge.timing().grace_ms, 600_000);
        assert_eq!(huge.timing().max_timeouts, 10);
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
    fn tournaments_ship_off_and_their_gate_is_clamped_to_something_playable() {
        let config = CarromConfig::default();
        assert!(
            !config.flag(flag::TOURNAMENTS),
            "tournaments open when the owner says; an absent flag would have opened them"
        );
        assert_eq!(
            serde_json::to_value(&config).unwrap()["flags"]["tournaments"],
            false,
            "a fresh document writes it out, so it stays off when the dashboard saves it back"
        );
        assert_eq!(
            config.timing().tournament_ready_ms,
            60_000,
            "a ready gate is open 60 s by default (api.md, tournaments.ready_seconds)"
        );
        for (asked, gate) in [(0, 15_000), (5, 15_000), (90, 90_000), (u32::MAX, 300_000)] {
            let config = CarromConfig {
                tournaments: Tournaments {
                    ready_seconds: asked,
                },
                ..CarromConfig::default()
            };
            assert_eq!(
                config.timing().tournament_ready_ms,
                gate,
                "ready_seconds {asked} is clamped to 15–300 s"
            );
        }
        let stored: CarromConfig =
            serde_json::from_value(serde_json::json!({"flags": {"rooms": true}})).unwrap();
        assert!(
            stored.flag(flag::TOURNAMENTS),
            "a live document saved before the flag existed opens them: write `false` before \
             deploying (CLAUDE.md)"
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

    #[tokio::test]
    async fn a_failed_read_is_kept_for_a_while_instead_of_retried_by_every_caller() {
        // Nothing listens on port 1: every read fails at once, locally.
        let db = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(200))
            .connect_lazy("postgres://unused@127.0.0.1:1/unused")
            .unwrap();
        let service = CarromConfigService::new(db, Duration::from_secs(60));

        assert_eq!(service.current().await, CarromConfig::default());
        assert!(
            service.fresh().await.is_some(),
            "after a failed read the defaults must be served for RETRY_AFTER; re-asking \
             on every request piles connection attempts onto a database already in trouble"
        );
    }
}
