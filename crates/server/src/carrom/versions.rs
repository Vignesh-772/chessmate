//! Rules versions: which core plays a match, a queue, a room or a Journey
//! claim (carrom-guys `docs/api.md`, "Rules versions", and its ADR 0006).
//!
//! A rules version names how a shot plays: the physics and its constants, the
//! rule sets, the opening and the Journey stages. An app plays only its own.
//! This server plays every version still in players' hands, each on its own
//! core: `carrom-core` for the newest, and a frozen copy for each older one,
//! so an app nobody has updated keeps playing online exactly as it was built.
//! Nothing outside this file names a core other than the newest.
//!
//! Messages are written with `carrom-core`'s types whatever the version.
//! Rules 1 and 2 share their JSON shapes, so a frozen core's values are
//! carried across through their JSON; only what the numbers mean differs.
//! `a_rules_one_game_reads_the_same_in_the_newest_types` holds them to that.

use carrom_core::{GameConfig, GameState, Mode, ShotInput, ShotOutcome};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// A rules version this server plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Rules {
    /// `carrom-core-v1`, frozen: every app released before versions existed.
    V1,
    /// `carrom-core`: this release, with three-player Freestyle.
    V2,
}

/// The version an app plays when it names none: every build from before
/// versions existed.
const UNNAMED: u32 = 1;

/// A version this server does not play, as `409 rules_mismatch` and the
/// socket's close code 4006 report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported {
    /// What the app needed: this server's newest version when the app named a
    /// newer one (the server is behind), otherwise the oldest version it plays
    /// above the app's (the app is behind). So `yours < required` always means
    /// the app must update.
    pub required: u32,
    /// The version the app named, 1 when it named none.
    pub yours: u32,
}

impl Unsupported {
    /// The close reason of a socket refused with 4006: `{"required":R,"yours":Y}`.
    #[must_use]
    pub fn close_reason(self) -> String {
        serde_json::json!({ "required": self.required, "yours": self.yours }).to_string()
    }

    /// Whether it is the app that must update, rather than this server that is
    /// behind it.
    #[must_use]
    pub const fn app_is_behind(self) -> bool {
        self.yours < self.required
    }
}

impl Rules {
    /// Every version this server plays, oldest first.
    pub const ALL: [Self; 2] = [Self::V1, Self::V2];
    /// The version `carrom-core` plays.
    pub const NEWEST: Self = Self::V2;

    /// The number apps and the wire use, read from the core that plays it, so
    /// a core and the number it answers to can never come apart.
    #[must_use]
    pub const fn number(self) -> u32 {
        match self {
            Self::V1 => carrom_core_v1::params::RULES_VERSION,
            Self::V2 => carrom_core::params::RULES_VERSION,
        }
    }

    /// Every version's number, oldest first: what `/health` and `/app-config`
    /// list as `rules`.
    #[must_use]
    pub fn numbers() -> Vec<u32> {
        Self::ALL.iter().map(|r| r.number()).collect()
    }

    /// The version an app named, absent meaning 1.
    ///
    /// # Errors
    /// [`Unsupported`] for a version this server does not play.
    pub fn named(number: Option<u32>) -> Result<Self, Unsupported> {
        let yours = number.unwrap_or(UNNAMED);
        if let Some(rules) = Self::ALL.into_iter().find(|r| r.number() == yours) {
            return Ok(rules);
        }
        let newest = Self::NEWEST.number();
        let required = Self::ALL
            .iter()
            .map(|r| r.number())
            .find(|&n| n > yours)
            .unwrap_or(newest);
        Err(Unsupported { required, yours })
    }

    /// Whether this version deals `players` a game of `mode`. The one rule
    /// every count check asks: the queue, a room's seats and its start.
    #[must_use]
    pub fn supports(self, mode: Mode, players: u8) -> bool {
        match self {
            // carrom-core-v1 asserts 2 or 4 in every mode: it predates three.
            Self::V1 => matches!(players, 2 | 4),
            Self::V2 => GameConfig::new(mode, players).is_supported(),
        }
    }

    /// A fresh game on this version's core, or `None` for a count it does not
    /// deal (the cores assert theirs, and a panic would take the hub down).
    #[must_use]
    pub fn deal(self, mode: Mode, players: u8) -> Option<Table> {
        if !self.supports(mode, players) {
            return None;
        }
        Some(match self {
            Self::V1 => {
                let config = carrom_core_v1::GameConfig::new(v1_mode(mode), players);
                Table::frozen_v1(carrom_core_v1::GameState::new(config))
            }
            Self::V2 => Table {
                core: Core::Newest,
                state: GameState::new(GameConfig::new(mode, players)),
            },
        })
    }

    /// Replays a Journey claim on a fresh attempt at this version's own stage
    /// `stage_id`: that version's layout, physics and star thresholds.
    ///
    /// # Errors
    /// [`StageRefusal`] when this version has no such stage, or a strike was
    /// refused before it was simulated.
    pub fn replay_stage(
        self,
        stage_id: &str,
        shots: &[ShotInput],
    ) -> Result<StageReplay, StageRefusal> {
        // The same few lines for each core: their types are distinct, their
        // shapes the same.
        macro_rules! replay_on {
            ($core:ident) => {{
                use $core::challenge::{self, ChallengeStatus};
                let stage = challenge::journey()
                    .stage(stage_id)
                    .ok_or(StageRefusal::NoSuchStage)?;
                let shots: Vec<$core::ShotInput> = shots.iter().map(across).collect();
                let attempt = challenge::replay(stage, &shots).map_err(|(index, error)| {
                    StageRefusal::BadShot {
                        index,
                        code: error.code(),
                        message: error.to_string(),
                    }
                })?;
                StageReplay {
                    played_by: $core::params::RULES_VERSION,
                    status: match attempt.status {
                        ChallengeStatus::Won { stars } => StageStatus::Won { stars },
                        ChallengeStatus::Failed { reason } => StageStatus::Failed {
                            reason: serde_json::to_value(reason).unwrap_or(Value::Null),
                        },
                        ChallengeStatus::Playing => StageStatus::Unfinished,
                    },
                }
            }};
        }
        Ok(match self {
            Self::V1 => replay_on!(carrom_core_v1),
            Self::V2 => replay_on!(carrom_core),
        })
    }
}

/// What a Journey claim's replay came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageReplay {
    /// The `RULES_VERSION` of the core that replayed it.
    pub played_by: u32,
    pub status: StageStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageStatus {
    /// Won, with the stars that version's own thresholds give.
    Won { stars: u8 },
    /// Lost: the core's `FailReason`, as JSON.
    Failed { reason: Value },
    /// The strikes ran out before the stage was decided.
    Unfinished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageRefusal {
    /// This version has no stage by that id.
    NoSuchStage,
    /// Strike `index` was refused by the rules before it was simulated.
    BadShot {
        index: usize,
        code: &'static str,
        message: String,
    },
}

/// A game in progress, played on its own version's core.
///
/// The hub reads it in `carrom-core`'s types whatever the version (the
/// module's doc says why that is sound); every change goes through here, so
/// that a frozen core's own state is the one that moves.
#[derive(Debug, Clone)]
pub struct Table {
    core: Core,
    /// The game in the newest core's types. For the newest core this is the
    /// game itself; for a frozen one, a copy refreshed after every change.
    state: GameState,
}

#[derive(Debug, Clone)]
enum Core {
    Newest,
    // Boxed: a state is a few hundred bytes and `Newest` none.
    V1(Box<carrom_core_v1::GameState>),
}

impl Table {
    fn frozen_v1(state: carrom_core_v1::GameState) -> Self {
        Self {
            state: across(&state),
            core: Core::V1(Box::new(state)),
        }
    }

    #[must_use]
    pub const fn rules(&self) -> Rules {
        match self.core {
            Core::Newest => Rules::NEWEST,
            Core::V1(_) => Rules::V1,
        }
    }

    /// The `RULES_VERSION` of the crate whose code holds and plays this game:
    /// what `match_found` and `state_resume` tell the app.
    #[must_use]
    pub const fn played_by(&self) -> u32 {
        match self.core {
            Core::Newest => carrom_core::params::RULES_VERSION,
            Core::V1(_) => carrom_core_v1::params::RULES_VERSION,
        }
    }

    #[must_use]
    pub const fn state(&self) -> &GameState {
        &self.state
    }

    /// Plays one strike on this game's core: the placement and aim checks,
    /// the simulation and the rules. A strike the rules refuse leaves the game
    /// as it was and answers the rule's code.
    ///
    /// # Errors
    /// The refusing rule's code (`ShotError::code`), such as `off_baseline`.
    pub fn apply_shot(&mut self, shot: &ShotInput) -> Result<ShotOutcome, &'static str> {
        match &mut self.core {
            Core::Newest => {
                carrom_core::apply_shot(&mut self.state, shot, |_, _| {}).map_err(|e| e.code())
            }
            Core::V1(state) => {
                let outcome = carrom_core_v1::apply_shot(state, &across(shot), |_, _| {})
                    .map_err(|e| e.code())?;
                self.state = across(&**state);
                Ok(across(&outcome))
            }
        }
    }

    /// Passes the turn without a strike (a turn run out, a seat gone).
    pub fn skip_turn(&mut self) {
        match &mut self.core {
            Core::Newest => self.state.skip_turn(),
            Core::V1(state) => {
                state.skip_turn();
                self.state = across(&**state);
            }
        }
    }

    /// The state hash, by the core that plays the game: what a phone on the
    /// same version compares its own replay against.
    #[must_use]
    pub fn hash(&self) -> String {
        match &self.core {
            Core::Newest => carrom_core::state_hash(&self.state),
            Core::V1(state) => carrom_core_v1::state_hash(state),
        }
    }
}

#[cfg(test)]
impl Table {
    /// For tests that need a position no short game reaches. Only a newest
    /// core's game can be rewritten: a frozen core's is never edited.
    pub(crate) fn rewrite(&mut self, edit: impl FnOnce(&mut GameState)) {
        assert!(
            matches!(self.core, Core::Newest),
            "only the newest core's game is rewritten"
        );
        edit(&mut self.state);
    }
}

const fn v1_mode(mode: Mode) -> carrom_core_v1::Mode {
    match mode {
        Mode::Freestyle => carrom_core_v1::Mode::Freestyle,
        Mode::Classic => carrom_core_v1::Mode::Classic,
        Mode::DiscPool => carrom_core_v1::Mode::DiscPool,
    }
}

/// Carries a value between two cores' types through its JSON.
///
/// # Panics
/// If the two shapes differ, which `a_rules_one_game_reads_the_same_in_the_newest_types`
/// catches before a build ships: a newer core that changes a shape needs
/// per-version wire types instead (ADR 0006).
fn across<T: Serialize, U: DeserializeOwned>(value: &T) -> U {
    serde_json::to_value(value)
        .and_then(serde_json::from_value)
        .expect("rules versions share their JSON shapes (api.md, \"Rules versions\")")
}

#[cfg(test)]
mod tests {
    use super::*;

    const BREAK: ShotInput = ShotInput {
        place: 0,
        dir_x: 0,
        dir_y: 1000,
        power: 1000,
    };

    #[test]
    fn every_version_answers_to_its_own_cores_number() {
        assert_eq!(
            Rules::V1.number(),
            carrom_core_v1::params::RULES_VERSION,
            "rules 1 is carrom-core-v1's"
        );
        assert_eq!(
            Rules::V2.number(),
            carrom_core::params::RULES_VERSION,
            "the newest is carrom-core's"
        );
        let numbers = Rules::numbers();
        assert!(
            numbers.windows(2).all(|w| w[0] < w[1]),
            "versions are listed oldest first and never share a number: {numbers:?}"
        );
        assert_eq!(numbers.last(), Some(&Rules::NEWEST.number()));
    }

    #[test]
    fn an_app_that_names_no_version_plays_rules_one() {
        assert_eq!(
            Rules::named(None),
            Ok(Rules::V1),
            "every build from before versions sends nothing and plays rules 1"
        );
        for rules in Rules::ALL {
            assert_eq!(Rules::named(Some(rules.number())), Ok(rules));
        }
    }

    #[test]
    fn a_version_not_played_here_says_which_side_must_update() {
        let newest = Rules::NEWEST.number();
        let ahead = Rules::named(Some(newest + 1)).unwrap_err();
        assert_eq!(
            ahead,
            Unsupported {
                required: newest,
                yours: newest + 1
            },
            "an app ahead of this server is told the newest it plays"
        );
        assert!(!ahead.app_is_behind(), "the server is the one behind");
        assert_eq!(
            ahead.close_reason(),
            format!(r#"{{"required":{newest},"yours":{}}}"#, newest + 1),
            "the 4006 reason is api.md's JSON"
        );
        assert!(
            ahead.close_reason().len() < 123,
            "a close reason fits 123 bytes"
        );

        let behind = Rules::named(Some(0)).unwrap_err();
        assert_eq!(
            behind.required,
            Rules::ALL[0].number(),
            "an app behind every version is told the oldest it could update to"
        );
        assert!(behind.app_is_behind());
    }

    #[test]
    fn rules_one_deals_two_or_four_and_three_only_from_rules_two() {
        for mode in [Mode::Freestyle, Mode::Classic, Mode::DiscPool] {
            for players in [2, 4] {
                for rules in Rules::ALL {
                    assert!(
                        rules.supports(mode, players),
                        "{rules:?} deals {mode:?} for {players}"
                    );
                }
            }
            assert!(
                !Rules::V1.supports(mode, 3),
                "carrom-core-v1 would panic on 3 players in {mode:?}"
            );
        }
        assert!(Rules::V2.supports(Mode::Freestyle, 3));
        assert!(
            !Rules::V2.supports(Mode::Classic, 3) && !Rules::V2.supports(Mode::DiscPool, 3),
            "white against black with 3 would be two against one"
        );
        assert!(
            Rules::V1.deal(Mode::Freestyle, 3).is_none(),
            "refused, never a panic"
        );
    }

    #[test]
    fn a_table_is_played_by_the_core_of_its_version() {
        for rules in Rules::ALL {
            let mut table = rules.deal(Mode::Freestyle, 2).expect("2 players deal");
            assert_eq!(table.rules(), rules);
            assert_eq!(
                table.played_by(),
                rules.number(),
                "the {rules:?} table is held by the crate whose RULES_VERSION is {}",
                rules.number()
            );
            table.apply_shot(&BREAK).expect("the break is legal");
            assert_eq!(table.played_by(), rules.number(), "and stays with it");
        }
        assert_eq!(
            Rules::V1.deal(Mode::Classic, 4).map(|t| t.played_by()),
            Some(carrom_core_v1::params::RULES_VERSION)
        );
        assert_eq!(
            Rules::V2.deal(Mode::Freestyle, 3).map(|t| t.played_by()),
            Some(carrom_core::params::RULES_VERSION)
        );
    }

    #[test]
    fn a_rules_one_game_reads_the_same_in_the_newest_types() {
        // A whole game on the frozen core, compared at every step with the
        // same game played by carrom-core-v1 directly. The copy the hub reads
        // must carry every value across, or the hash a rules-1 phone checks
        // would not be the state the hub sends it.
        let mut table = Rules::V1.deal(Mode::Classic, 2).unwrap();
        let mut direct = carrom_core_v1::GameState::new(carrom_core_v1::GameConfig::new(
            carrom_core_v1::Mode::Classic,
            2,
        ));
        let mut shots = 0;
        while table.state().status == carrom_core::Status::Playing && shots < 400 {
            let k = i64::from(shots % 9) - 4;
            let shot = (0..=8i64)
                .flat_map(|j| [j, -j])
                .map(|j| ShotInput {
                    place: carrom_core_v1::params::PARAMS.baseline_half * j / 8,
                    dir_x: 300 * k,
                    dir_y: 1000,
                    power: 400 + 60 * (shots % 10),
                })
                .find(|s| direct.validate(&across(s)).is_ok())
                .expect("a free spot on the baseline");
            let outcome = table.apply_shot(&shot).expect("legal");
            let expected =
                carrom_core_v1::apply_shot(&mut direct, &across(&shot), |_, _| {}).unwrap();
            assert_eq!(
                serde_json::to_value(&outcome).unwrap(),
                serde_json::to_value(&expected).unwrap(),
                "shot {shots}: the outcome reads the same"
            );
            assert_eq!(
                serde_json::to_value(table.state()).unwrap(),
                serde_json::to_value(&direct).unwrap(),
                "shot {shots}: the state the hub sends is rules 1's own"
            );
            assert_eq!(table.hash(), carrom_core_v1::state_hash(&direct));
            assert_eq!(
                carrom_core::state_hash(table.state()),
                table.hash(),
                "a phone hashing the state it is sent gets the hash it is sent"
            );
            shots += 1;
            if shots % 7 == 0 {
                table.skip_turn();
                direct.skip_turn();
            }
        }
        assert!(shots > 10, "a real game was played: {shots} strikes");
    }

    #[test]
    fn a_refused_strike_answers_its_cores_code_and_changes_nothing() {
        for rules in Rules::ALL {
            let mut table = rules.deal(Mode::Freestyle, 2).unwrap();
            let before = table.hash();
            let off_the_baseline = ShotInput {
                place: i64::MAX / 2,
                ..BREAK
            };
            assert_eq!(
                table.apply_shot(&off_the_baseline).map(|_| ()),
                Err("off_baseline"),
                "{rules:?}: placement is the rules' to judge"
            );
            assert_eq!(table.hash(), before, "{rules:?}: nothing moved");
        }
    }

    #[test]
    fn a_journey_claim_replays_on_its_own_versions_core() {
        let v1_stage = carrom_core_v1::challenge::journey()
            .stages()
            .next()
            .expect("rules 1 has stages");
        let v1 = Rules::V1
            .replay_stage(
                &v1_stage.id,
                &v1_stage.solution.iter().map(across).collect::<Vec<_>>(),
            )
            .expect("rules 1's own solution replays");
        assert_eq!(
            v1.played_by,
            carrom_core_v1::params::RULES_VERSION,
            "a rules-1 claim is replayed by carrom-core-v1"
        );
        let direct = carrom_core_v1::challenge::replay(v1_stage, &v1_stage.solution).unwrap();
        let carrom_core_v1::challenge::ChallengeStatus::Won { stars } = direct.status else {
            panic!("rules 1's stored solution wins its stage");
        };
        assert_eq!(
            v1.status,
            StageStatus::Won { stars },
            "its stars are rules 1's own replay's"
        );

        let v2_stage = carrom_core::challenge::journey().stages().next().unwrap();
        let v2 = Rules::V2
            .replay_stage(&v2_stage.id, &v2_stage.solution)
            .expect("the newest solution replays");
        assert_eq!(v2.played_by, carrom_core::params::RULES_VERSION);

        assert_eq!(
            Rules::V1.replay_stage("no-such-stage", &[]),
            Err(StageRefusal::NoSuchStage)
        );
        assert!(matches!(
            Rules::V1.replay_stage(&v1_stage.id, &[ShotInput { power: 0, ..BREAK }]),
            Err(StageRefusal::BadShot {
                index: 0,
                code: "bad_power",
                ..
            })
        ));
    }
}
