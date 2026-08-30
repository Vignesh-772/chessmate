//! The live-game hub: who is connected, who is queued, and which games are running.
//!
//! Deliberately free of WebSocket types. Everything here is "message in,
//! messages out", which is what lets the whole matchmaking-to-checkmate flow be
//! tested without opening a socket.

use std::collections::HashMap;

use chrono::Utc;
use uuid::Uuid;

use super::matchmaker::Matchmaker;
use super::room::{Applied, Colour, GameResult, GameRoom, Rejection};

/// Everything needed to archive and rate a game that has just ended.
///
/// The hub produces these and the caller writes them. Keeping the database out
/// of here is what lets the whole matchmaking-to-checkmate flow be tested
/// without a connection, and it means a slow write can never stall the game
/// loop: the players have already been told the result by the time this is
/// drained.
#[derive(Debug, Clone, PartialEq)]
pub struct FinishedGame {
    pub game_id: Uuid,
    pub white: Uuid,
    pub black: Uuid,
    pub time_control: String,
    pub result: GameResult,
    /// Moves in UCI, which is what a client needs to replay the game for review.
    pub moves: Vec<String>,
    pub final_fen: String,
    /// When the clock started. The end time is stamped by whoever persists
    /// this, so the hub keeps its rule of never reading the wall clock.
    pub started_at_ms: u64,
    /// How this game should be recorded: rated or not, arena or not.
    pub meta: GameMeta,
}

/// Something to send to one player.
#[derive(Debug, Clone, PartialEq)]
pub struct Outbound {
    pub to: Uuid,
    pub message: Event,
}

/// What the hub emits. Mapped to the wire protocol by the socket layer.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    MatchFound {
        game_id: Uuid,
        your_colour: Colour,
        opponent: Uuid,
        time_control: String,
        white_ms: u64,
        black_ms: u64,
        /// Set when this game is an arena pairing, so the client knows to send
        /// the player back to that arena's lobby afterwards rather than to
        /// wherever they happened to start from.
        tournament: Option<Uuid>,
    },
    MoveApplied {
        game_id: Uuid,
        applied: Box<Applied>,
    },
    MoveRejected {
        game_id: Uuid,
        seq: u64,
        reason: String,
    },
    ClockSync {
        game_id: Uuid,
        white_ms: u64,
        black_ms: u64,
    },
    GameOver {
        game_id: Uuid,
        result: GameResult,
    },
    StateResume {
        game_id: Uuid,
        fen: String,
        history: Vec<String>,
        white_ms: u64,
        black_ms: u64,
        your_colour: Colour,
        /// Carried so the socket layer can name the players again. A client
        /// that resumes after being killed never saw the `MatchFound` that
        /// introduced them, and a board with two anonymous clocks is a
        /// different screen from the one they left.
        opponent: Uuid,
        time_control: String,
    },
    /// Nobody suitable turned up. Better than a spinner.
    OfferBotGame {
        time_control: String,
    },
    OpponentDisconnected {
        game_id: Uuid,
        grace_seconds: u64,
    },
    OpponentReconnected {
        game_id: Uuid,
    },
}

/// How long a disconnected player has to come back.
///
/// Their clock keeps running while they are away, which is the standard and
/// fair behaviour: a bad connection is not a way to buy thinking time.
pub const GRACE_SECONDS: u64 = 60;

#[derive(Default)]
pub struct Hub {
    rooms: HashMap<Uuid, GameRoom>,
    /// Which game each player is in, so a reconnect can find its way home.
    playing: HashMap<Uuid, Uuid>,
    disconnected_at_ms: HashMap<Uuid, u64>,
    matchmaker: Matchmaker,
    /// Games that ended since the last drain, waiting to be archived and rated.
    finished: Vec<FinishedGame>,
    /// Anything about a game that the rules do not care about but the archive
    /// does. Absent means the ordinary case: a rated ladder game.
    meta: HashMap<Uuid, GameMeta>,
}

/// How a game should be recorded, as distinct from how it is played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GameMeta {
    /// Set when the game was an arena pairing, so the result can be scored.
    pub tournament: Option<Uuid>,
    /// Private games between friends are unrated by default: a code you hand
    /// to someone is exactly the shape of a rating farm.
    pub rated: bool,
}

impl GameMeta {
    /// The ordinary ladder game: rated, not part of anything.
    #[must_use]
    pub fn ranked() -> Self {
        Self {
            tournament: None,
            rated: true,
        }
    }

    #[must_use]
    pub fn arena(tournament: Uuid) -> Self {
        Self {
            tournament: Some(tournament),
            rated: true,
        }
    }

    #[must_use]
    pub fn friendly(rated: bool) -> Self {
        Self {
            tournament: None,
            rated,
        }
    }
}

impl Hub {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn game_of(&self, player: Uuid) -> Option<Uuid> {
        self.playing.get(&player).copied()
    }

    #[must_use]
    pub fn room(&self, game_id: Uuid) -> Option<&GameRoom> {
        self.rooms.get(&game_id)
    }

    /// Takes the games that have ended since the last call, for the caller to
    /// archive and rate. Draining rather than peeking is deliberate: a game
    /// must be settled exactly once, and leaving it here until someone has
    /// taken responsibility for it is how that is guaranteed.
    pub fn take_finished(&mut self) -> Vec<FinishedGame> {
        std::mem::take(&mut self.finished)
    }

    /// Queue for a game, pairing immediately if somebody suitable is waiting.
    /// Convenience for callers with nobody blocked.
    pub fn queue(
        &mut self,
        player: Uuid,
        rating: f64,
        time_control: &str,
        now_ms: u64,
        colour_seed: bool,
    ) -> Vec<Outbound> {
        self.queue_avoiding(player, rating, time_control, now_ms, colour_seed, &[])
    }

    pub fn queue_avoiding(
        &mut self,
        player: Uuid,
        rating: f64,
        time_control: &str,
        now_ms: u64,
        colour_seed: bool,
        avoid: &[Uuid],
    ) -> Vec<Outbound> {
        // Somebody already in a game cannot also be in the queue.
        if self.playing.contains_key(&player) {
            return Vec::new();
        }

        let Some(pairing) =
            self.matchmaker
                .join_avoiding(time_control, player, rating, now_ms, colour_seed, avoid)
        else {
            return Vec::new();
        };

        self.start_game(
            pairing.white,
            pairing.black,
            &pairing.time_control,
            now_ms,
            GameMeta::ranked(),
        )
    }

    /// Starts a game between two specific players, bypassing the queue.
    ///
    /// This is how a private room and an arena pairing both begin. It is the
    /// same code path as matchmaking on purpose: a game started any other way
    /// would be one the resume, flag and abandonment logic has never seen.
    ///
    /// Returns nothing if either player is already in a game, so a stale
    /// invitation cannot pull somebody out of a game they are playing.
    pub fn start_game(
        &mut self,
        white: Uuid,
        black: Uuid,
        time_control: &str,
        now_ms: u64,
        meta: GameMeta,
    ) -> Vec<Outbound> {
        if white == black || self.playing.contains_key(&white) || self.playing.contains_key(&black)
        {
            return Vec::new();
        }

        let game_id = Uuid::new_v4();
        let Ok(room) = GameRoom::new(game_id, white, black, time_control, now_ms) else {
            // An unrecognised time control should never reach here; if it does,
            // dropping the pairing is better than panicking a live server.
            return Vec::new();
        };

        // Neither player can still be queued for something else.
        self.matchmaker.leave(white);
        self.matchmaker.leave(black);

        let white_ms = room.remaining_ms(Colour::White, now_ms);
        let black_ms = room.remaining_ms(Colour::Black, now_ms);
        self.playing.insert(white, game_id);
        self.playing.insert(black, game_id);
        self.rooms.insert(game_id, room);
        self.meta.insert(game_id, meta);

        vec![
            Outbound {
                to: white,
                message: Event::MatchFound {
                    game_id,
                    your_colour: Colour::White,
                    opponent: black,
                    time_control: time_control.to_owned(),
                    white_ms,
                    black_ms,
                    tournament: meta.tournament,
                },
            },
            Outbound {
                to: black,
                message: Event::MatchFound {
                    game_id,
                    your_colour: Colour::Black,
                    opponent: white,
                    time_control: time_control.to_owned(),
                    white_ms,
                    black_ms,
                    tournament: meta.tournament,
                },
            },
        ]
    }

    /// True when this player is in a game right now.
    #[must_use]
    pub fn is_playing(&self, player: Uuid) -> bool {
        self.playing.contains_key(&player)
    }

    pub fn leave_queue(&mut self, player: Uuid) {
        self.matchmaker.leave(player);
    }

    /// Anyone who has waited long enough to be offered a bot game.
    pub fn stale_queues(&self, now_ms: u64) -> Vec<Outbound> {
        self.matchmaker
            .stale(now_ms)
            .into_iter()
            .map(|player| Outbound {
                to: player,
                message: Event::OfferBotGame {
                    time_control: String::new(),
                },
            })
            .collect()
    }

    /// Applies a move and tells both players what happened.
    ///
    /// A rejection goes only to the player who sent it: their opponent has no
    /// business knowing they tried something illegal, and telling them would
    /// leak information about what is being clicked.
    pub fn play(
        &mut self,
        player: Uuid,
        game_id: Uuid,
        uci: &str,
        seq: u64,
        now_ms: u64,
    ) -> Vec<Outbound> {
        let Some(room) = self.rooms.get_mut(&game_id) else {
            return vec![Outbound {
                to: player,
                message: Event::MoveRejected {
                    game_id,
                    seq,
                    reason: "no such game".to_owned(),
                },
            }];
        };

        let opponent = match room.colour_of(player) {
            Some(Colour::White) => room.black,
            Some(Colour::Black) => room.white,
            None => {
                return vec![Outbound {
                    to: player,
                    message: Event::MoveRejected {
                        game_id,
                        seq,
                        reason: Rejection::NotAPlayer.to_string(),
                    },
                }];
            }
        };

        match room.play(player, uci, now_ms) {
            Err(rejection) => {
                let mut out = vec![Outbound {
                    to: player,
                    message: Event::MoveRejected {
                        game_id,
                        seq,
                        reason: rejection.to_string(),
                    },
                }];
                // A flag can fall while rejecting; both players need to know.
                if let Some(result) = room.result() {
                    out.extend(self.finish(game_id, result, player, opponent));
                }
                out
            }
            Ok(applied) => {
                let result = applied.result;
                let boxed = Box::new(applied);
                let mut out = vec![
                    Outbound {
                        to: player,
                        message: Event::MoveApplied {
                            game_id,
                            applied: boxed.clone(),
                        },
                    },
                    Outbound {
                        to: opponent,
                        message: Event::MoveApplied {
                            game_id,
                            applied: boxed,
                        },
                    },
                ];
                if let Some(result) = result {
                    out.extend(self.finish(game_id, result, player, opponent));
                }
                out
            }
        }
    }

    pub fn resign(&mut self, player: Uuid, game_id: Uuid) -> Vec<Outbound> {
        let Some(room) = self.rooms.get_mut(&game_id) else {
            return Vec::new();
        };
        let opponent = match room.colour_of(player) {
            Some(Colour::White) => room.black,
            Some(Colour::Black) => room.white,
            None => return Vec::new(),
        };
        match room.resign(player) {
            Ok(result) => self.finish(game_id, result, player, opponent),
            Err(_) => Vec::new(),
        }
    }

    /// Ends any game whose clock has run out. Called on a timer.
    pub fn sweep_clocks(&mut self, now_ms: u64) -> Vec<Outbound> {
        let expired: Vec<(Uuid, GameResult, Uuid, Uuid)> = self
            .rooms
            .iter_mut()
            .filter_map(|(id, room)| {
                room.check_flag(now_ms)
                    .map(|result| (*id, result, room.white, room.black))
            })
            .collect();

        expired
            .into_iter()
            .flat_map(|(id, result, white, black)| self.finish(id, result, white, black))
            .collect()
    }

    /// Marks a player as gone. Their clock keeps running.
    pub fn disconnected(&mut self, player: Uuid, now_ms: u64) -> Vec<Outbound> {
        self.matchmaker.leave(player);
        let Some(&game_id) = self.playing.get(&player) else {
            return Vec::new();
        };
        self.disconnected_at_ms.insert(player, now_ms);
        let Some(room) = self.rooms.get(&game_id) else {
            return Vec::new();
        };
        let opponent = match room.colour_of(player) {
            Some(Colour::White) => room.black,
            Some(Colour::Black) => room.white,
            None => return Vec::new(),
        };
        vec![Outbound {
            to: opponent,
            message: Event::OpponentDisconnected {
                game_id,
                grace_seconds: GRACE_SECONDS,
            },
        }]
    }

    /// Awards games whose absent player never came back.
    /// Ends the game this player is in, right now, as an abandonment.
    ///
    /// The grace period exists so a train tunnel does not cost somebody a
    /// game. It should not also mean that a player who has plainly gone —
    /// closed the app, no socket — blocks themselves out of starting anything
    /// else for a minute, which is how "you are already in a game" ends up in
    /// front of somebody who is manifestly not.
    ///
    /// Callers must establish that the player is actually away. The hub does
    /// not know about sockets.
    pub fn forfeit(&mut self, player: Uuid) -> Vec<Outbound> {
        self.disconnected_at_ms.remove(&player);
        let Some(&game_id) = self.playing.get(&player) else {
            return Vec::new();
        };
        let Some(room) = self.rooms.get_mut(&game_id) else {
            return Vec::new();
        };
        let (white, black) = (room.white, room.black);
        match room.abandon(player) {
            Ok(result) => self.finish(game_id, result, white, black),
            Err(_) => Vec::new(),
        }
    }

    pub fn sweep_abandoned(&mut self, now_ms: u64) -> Vec<Outbound> {
        let gone: Vec<Uuid> = self
            .disconnected_at_ms
            .iter()
            .filter(|(_, since)| now_ms.saturating_sub(**since) >= GRACE_SECONDS * 1_000)
            .map(|(player, _)| *player)
            .collect();

        let mut out = Vec::new();
        for player in gone {
            self.disconnected_at_ms.remove(&player);
            let Some(&game_id) = self.playing.get(&player) else {
                continue;
            };
            let Some(room) = self.rooms.get_mut(&game_id) else {
                continue;
            };
            let (white, black) = (room.white, room.black);
            if let Ok(result) = room.abandon(player) {
                out.extend(self.finish(game_id, result, white, black));
            }
        }
        out
    }

    /// Rejoins a game in progress, with everything needed to redraw it.
    pub fn resume(&mut self, player: Uuid, now_ms: u64) -> Vec<Outbound> {
        self.disconnected_at_ms.remove(&player);
        let Some(&game_id) = self.playing.get(&player) else {
            return Vec::new();
        };
        let Some(room) = self.rooms.get(&game_id) else {
            return Vec::new();
        };
        let Some(colour) = room.colour_of(player) else {
            return Vec::new();
        };
        let opponent = if colour == Colour::White {
            room.black
        } else {
            room.white
        };

        vec![
            Outbound {
                to: player,
                message: Event::StateResume {
                    game_id,
                    fen: room.fen(),
                    history: room.history().to_vec(),
                    white_ms: room.remaining_ms(Colour::White, now_ms),
                    black_ms: room.remaining_ms(Colour::Black, now_ms),
                    your_colour: colour,
                    opponent,
                    time_control: room.time_control.clone(),
                },
            },
            Outbound {
                to: opponent,
                message: Event::OpponentReconnected { game_id },
            },
        ]
    }

    /// Tears a finished game down, records it for rating, and tells both sides.
    fn finish(&mut self, game_id: Uuid, result: GameResult, a: Uuid, b: Uuid) -> Vec<Outbound> {
        // White and black come from the room rather than from the caller's
        // (player, opponent) pair, which is in whichever order the losing side
        // happened to be. Getting this backwards would invert every rating.
        if let Some(room) = self.rooms.remove(&game_id) {
            self.finished.push(FinishedGame {
                game_id,
                white: room.white,
                black: room.black,
                time_control: room.time_control.clone(),
                result,
                moves: room.history().to_vec(),
                final_fen: room.fen(),
                started_at_ms: room.started_at_ms(),
                meta: self.meta.remove(&game_id).unwrap_or_else(GameMeta::ranked),
            });
        }
        self.playing.remove(&a);
        self.playing.remove(&b);
        self.disconnected_at_ms.remove(&a);
        self.disconnected_at_ms.remove(&b);
        vec![
            Outbound {
                to: a,
                message: Event::GameOver { game_id, result },
            },
            Outbound {
                to: b,
                message: Event::GameOver { game_id, result },
            },
        ]
    }
}

/// Milliseconds since the epoch, for callers that do not have their own clock.
#[must_use]
pub fn now_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

/// Maps a finished game onto the rating outcomes for White and Black.
///
/// Every finished game counts, abandonment included. If quitting a lost
/// position were free it would quickly become the correct strategy.
#[must_use]
pub fn rating_outcomes(result: GameResult) -> (crate::rating::Outcome, crate::rating::Outcome) {
    use crate::rating::Outcome;
    match result {
        GameResult::WhiteWins(_) => (Outcome::Win, Outcome::Loss),
        GameResult::BlackWins(_) => (Outcome::Loss, Outcome::Win),
        GameResult::Draw(_) => (Outcome::Draw, Outcome::Draw),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::room::Termination;

    fn player(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn sent_to(events: &[Outbound], who: Uuid) -> Vec<&Event> {
        events
            .iter()
            .filter(|o| o.to == who)
            .map(|o| &o.message)
            .collect()
    }

    /// Queues two compatible players and returns the hub plus the game id.
    fn paired() -> (Hub, Uuid) {
        let mut hub = Hub::new();
        assert!(hub.queue(player(1), 1500.0, "3+2", 0, true).is_empty());
        let events = hub.queue(player(2), 1510.0, "3+2", 100, true);
        let game_id = match sent_to(&events, player(1))[0] {
            Event::MatchFound { game_id, .. } => *game_id,
            other => panic!("expected a match, got {other:?}"),
        };
        (hub, game_id)
    }

    #[test]
    fn the_first_player_waits_and_the_second_starts_a_game() {
        let (hub, game_id) = paired();
        assert_eq!(hub.game_of(player(1)), Some(game_id));
        assert_eq!(hub.game_of(player(2)), Some(game_id));
    }

    #[test]
    fn both_players_are_told_their_own_colour() {
        let mut hub = Hub::new();
        hub.queue(player(1), 1500.0, "3+2", 0, true);
        let events = hub.queue(player(2), 1510.0, "3+2", 100, true);

        let colour = |who: Uuid| match sent_to(&events, who)[0] {
            Event::MatchFound { your_colour, .. } => *your_colour,
            other => panic!("{other:?}"),
        };
        assert_ne!(colour(player(1)), colour(player(2)));
    }

    #[test]
    fn a_move_reaches_both_players() {
        let (mut hub, game_id) = paired();
        let white = if hub.room(game_id).unwrap().white == player(1) {
            player(1)
        } else {
            player(2)
        };
        let events = hub.play(white, game_id, "e2e4", 1, 1_000);
        assert_eq!(events.len(), 2, "a legal move is everybody's business");
        for event in events {
            assert!(matches!(event.message, Event::MoveApplied { .. }));
        }
    }

    #[test]
    fn a_rejection_goes_only_to_the_player_who_earned_it() {
        // Telling the opponent would leak what is being clicked.
        let (mut hub, game_id) = paired();
        let black = hub.room(game_id).unwrap().black;
        let events = hub.play(black, game_id, "e7e5", 7, 1_000);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].to, black);
        match &events[0].message {
            Event::MoveRejected { seq, reason, .. } => {
                assert_eq!(*seq, 7, "the client needs to know which move to roll back");
                assert!(reason.contains("turn"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn checkmate_ends_the_game_for_both_players() {
        let (mut hub, game_id) = paired();
        let (white, black) = {
            let room = hub.room(game_id).unwrap();
            (room.white, room.black)
        };
        for (i, uci) in ["f2f3", "e7e5", "g2g4", "d8h4"].iter().enumerate() {
            let who = if i % 2 == 0 { white } else { black };
            let events = hub.play(who, game_id, uci, i as u64, (i as u64 + 1) * 1_000);
            if i == 3 {
                let over: Vec<_> = events
                    .iter()
                    .filter(|e| matches!(e.message, Event::GameOver { .. }))
                    .collect();
                assert_eq!(over.len(), 2, "both sides learn the game is over");
            }
        }
        assert_eq!(hub.game_of(white), None, "the room is torn down");
        assert!(hub.room(game_id).is_none());
    }

    #[test]
    fn resigning_ends_it() {
        let (mut hub, game_id) = paired();
        let white = hub.room(game_id).unwrap().white;
        let events = hub.resign(white, game_id);
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events[0].message,
            Event::GameOver {
                result: GameResult::BlackWins(Termination::Resignation),
                ..
            }
        ));
    }

    #[test]
    fn a_clock_sweep_ends_games_nobody_is_playing() {
        let mut hub = Hub::new();
        hub.queue(player(1), 1500.0, "1+0", 0, true);
        hub.queue(player(2), 1500.0, "1+0", 0, true);
        assert!(hub.sweep_clocks(30_000).is_empty());

        let events = hub.sweep_clocks(61_000);
        assert_eq!(
            events.len(),
            2,
            "silence is not a defence against the clock"
        );
        assert!(matches!(
            events[0].message,
            Event::GameOver {
                result: GameResult::BlackWins(Termination::Timeout),
                ..
            }
        ));
    }

    #[test]
    fn a_disconnect_warns_the_opponent_and_starts_the_grace_period() {
        let (mut hub, game_id) = paired();
        let white = hub.room(game_id).unwrap().white;
        let black = hub.room(game_id).unwrap().black;

        let events = hub.disconnected(white, 5_000);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].to, black);
        assert!(matches!(
            events[0].message,
            Event::OpponentDisconnected {
                grace_seconds: GRACE_SECONDS,
                ..
            }
        ));
    }

    #[test]
    fn coming_back_inside_the_grace_period_restores_the_game() {
        let (mut hub, game_id) = paired();
        let white = hub.room(game_id).unwrap().white;
        hub.play(white, game_id, "d2d4", 1, 1_000);
        hub.disconnected(white, 2_000);

        let events = hub.resume(white, 10_000);
        let resumed = sent_to(&events, white);
        match resumed[0] {
            Event::StateResume { history, fen, .. } => {
                assert_eq!(history, &["d2d4"], "the game is replayed, not restarted");
                assert!(fen.contains(" b "));
            }
            other => panic!("{other:?}"),
        }
        assert!(hub.sweep_abandoned(120_000).is_empty(), "they came back");
        assert_eq!(hub.game_of(white), Some(game_id));
    }

    #[test]
    fn never_coming_back_loses_the_game() {
        let (mut hub, game_id) = paired();
        let white = hub.room(game_id).unwrap().white;
        hub.disconnected(white, 0);

        assert!(hub.sweep_abandoned(30_000).is_empty(), "still inside grace");
        let events = hub.sweep_abandoned(61_000);
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events[0].message,
            Event::GameOver {
                result: GameResult::BlackWins(Termination::Abandoned),
                ..
            }
        ));
    }

    #[test]
    fn a_player_already_in_a_game_cannot_queue_for_another() {
        let (mut hub, _) = paired();
        assert!(hub.queue(player(1), 1500.0, "3+2", 5_000, true).is_empty());
    }

    #[test]
    fn the_hub_actually_passes_the_block_list_to_the_matchmaker() {
        // Regression guard. The matchmaker had its own test for this, and the
        // hub still called the unfiltered join — so blocking compiled, tested
        // green, and did nothing. Clippy's unused-variable warning was the only
        // thing that noticed.
        let mut hub = Hub::new();
        hub.queue(player(1), 1500.0, "3+2", 0, true);
        let events = hub.queue_avoiding(player(2), 1500.0, "3+2", 0, true, &[player(1)]);
        assert!(
            events.is_empty(),
            "a blocked pair must not be matched, however well their ratings fit"
        );
        assert_eq!(hub.game_of(player(2)), None);
    }

    #[test]
    fn a_long_wait_is_offered_a_bot() {
        let mut hub = Hub::new();
        hub.queue(player(1), 1500.0, "3+2", 0, true);
        assert!(hub.stale_queues(30_000).is_empty());
        assert_eq!(hub.stale_queues(60_000).len(), 1);
    }

    #[test]
    fn a_finished_game_records_white_and_black_the_right_way_round() {
        // The bug this guards against inverts every rating on the server: the
        // loser resigns, so `finish` is called with (loser, winner), and taking
        // white from the first argument would credit the win to whoever lost.
        let (mut hub, game_id) = paired();
        let room = hub.room(game_id).unwrap();
        let (white, black) = (room.white, room.black);

        hub.resign(black, game_id);

        let finished = hub.take_finished();
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].white, white);
        assert_eq!(finished[0].black, black);
        assert_eq!(
            finished[0].result,
            GameResult::WhiteWins(Termination::Resignation)
        );
        assert_eq!(
            rating_outcomes(finished[0].result).0,
            crate::rating::Outcome::Win
        );
    }

    #[test]
    fn finished_games_are_drained_not_replayed() {
        // A game settled twice would apply its rating change twice.
        let (mut hub, game_id) = paired();
        let white = hub.room(game_id).unwrap().white;
        hub.resign(white, game_id);

        assert_eq!(hub.take_finished().len(), 1);
        assert!(hub.take_finished().is_empty());
    }

    #[test]
    fn a_finished_game_carries_the_moves_that_were_played() {
        let (mut hub, game_id) = paired();
        let room = hub.room(game_id).unwrap();
        let (white, black) = (room.white, room.black);
        hub.play(white, game_id, "e2e4", 1, 1_000);
        hub.play(black, game_id, "e7e5", 2, 2_000);
        hub.resign(black, game_id);

        let finished = hub.take_finished();
        assert_eq!(finished[0].moves, vec!["e2e4", "e7e5"]);
        assert!(finished[0].final_fen.contains("KQkq"));
    }

    #[test]
    fn every_finished_game_produces_two_rating_outcomes() {
        use crate::rating::Outcome;
        assert_eq!(
            rating_outcomes(GameResult::WhiteWins(Termination::Checkmate)),
            (Outcome::Win, Outcome::Loss)
        );
        assert_eq!(
            rating_outcomes(GameResult::Draw(Termination::Stalemate)),
            (Outcome::Draw, Outcome::Draw)
        );
        assert_eq!(
            rating_outcomes(GameResult::BlackWins(Termination::Abandoned)),
            (Outcome::Loss, Outcome::Win),
            "quitting a lost position must not be free"
        );
    }
}
