//! One live game, and the only place its state may change.
//!
//! Everything a dishonest client could gain from is decided here: whether a
//! move is legal, whose turn it is, how much time each side has left, and who
//! won. The client renders an optimistic move for responsiveness and reconciles
//! on the echo — but this is what actually happened.

use chess_core::{Clock, ClockError, Game, MoveError, Side, Status};

use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colour {
    White,
    Black,
}

impl Colour {
    fn as_side(self) -> Side {
        match self {
            Colour::White => Side::White,
            Colour::Black => Side::Black,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameResult {
    WhiteWins(Termination),
    BlackWins(Termination),
    Draw(Termination),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Termination {
    Checkmate,
    Resignation,
    Timeout,
    Stalemate,
    InsufficientMaterial,
    Agreement,
    Abandoned,
    SeventyFiveMoveRule,
    FivefoldRepetition,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Rejection {
    #[error("it is not your turn")]
    NotYourTurn,
    #[error("you are not in this game")]
    NotAPlayer,
    #[error("the game is already over")]
    GameOver,
    #[error("{0}")]
    Illegal(String),
}

/// A move the server accepted, with everything the wire protocol needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub uci: String,
    pub san: String,
    pub fen: String,
    pub white_ms: u64,
    pub black_ms: u64,
    pub result: Option<GameResult>,
}

/// The wire and database spelling of a result: ("white_wins", "checkmate").
///
/// Lives beside `GameResult` rather than in the socket layer because the
/// archive stores the same strings, and two independent stringifiers would
/// drift the moment a termination is added.
#[must_use]
pub fn describe(result: GameResult) -> (&'static str, &'static str) {
    let reason = |t: Termination| match t {
        Termination::Checkmate => "checkmate",
        Termination::Resignation => "resignation",
        Termination::Timeout => "timeout",
        Termination::Stalemate => "stalemate",
        Termination::InsufficientMaterial => "insufficient_material",
        Termination::Agreement => "agreement",
        Termination::Abandoned => "abandoned",
        Termination::SeventyFiveMoveRule => "seventy_five_move_rule",
        Termination::FivefoldRepetition => "fivefold_repetition",
    };
    match result {
        GameResult::WhiteWins(t) => ("white_wins", reason(t)),
        GameResult::BlackWins(t) => ("black_wins", reason(t)),
        GameResult::Draw(t) => ("draw", reason(t)),
    }
}

/// Parses `"3+2"` into milliseconds of initial time and increment.
///
/// # Errors
/// Returns `None` for anything that is not `<minutes>+<seconds>`.
#[must_use]
pub fn parse_time_control(spec: &str) -> Option<(u64, u64)> {
    let (minutes, increment) = spec.split_once('+')?;
    let minutes: u64 = minutes.trim().parse().ok()?;
    let increment: u64 = increment.trim().parse().ok()?;
    // A game with no time at all is not a time control, it is a bug.
    if minutes == 0 && increment == 0 {
        return None;
    }
    Some((minutes * 60_000, increment * 1_000))
}

pub struct GameRoom {
    pub id: Uuid,
    pub white: Uuid,
    pub black: Uuid,
    pub time_control: String,
    game: Game,
    clock: Clock,
    result: Option<GameResult>,
    started_at_ms: u64,
}

impl GameRoom {
    /// # Errors
    /// If the time control is not understood.
    pub fn new(
        id: Uuid,
        white: Uuid,
        black: Uuid,
        time_control: &str,
        started_at_ms: u64,
    ) -> Result<Self, String> {
        let (initial, increment) = parse_time_control(time_control)
            .ok_or_else(|| format!("unrecognised time control `{time_control}`"))?;
        Ok(Self {
            id,
            white,
            black,
            time_control: time_control.to_owned(),
            game: Game::new(),
            clock: Clock::new(initial, increment, started_at_ms),
            result: None,
            started_at_ms,
        })
    }

    #[must_use]
    pub fn result(&self) -> Option<GameResult> {
        self.result
    }

    /// When the clock started, for the archived game record.
    #[must_use]
    pub fn started_at_ms(&self) -> u64 {
        self.started_at_ms
    }

    #[must_use]
    pub fn fen(&self) -> String {
        self.game.fen()
    }

    #[must_use]
    pub fn history(&self) -> &[String] {
        self.game.history_uci()
    }

    #[must_use]
    pub fn remaining_ms(&self, colour: Colour, now_ms: u64) -> u64 {
        self.clock.remaining_ms(colour.as_side(), now_ms)
    }

    #[must_use]
    pub fn colour_of(&self, player: Uuid) -> Option<Colour> {
        if player == self.white {
            Some(Colour::White)
        } else if player == self.black {
            Some(Colour::Black)
        } else {
            None
        }
    }

    /// Applies a move, if it is this player's to make and legal.
    ///
    /// # Errors
    /// A [`Rejection`] naming why. The room is unchanged on every error path,
    /// which is what lets the client roll its optimistic move back cleanly.
    pub fn play(&mut self, player: Uuid, uci: &str, now_ms: u64) -> Result<Applied, Rejection> {
        if self.result.is_some() {
            return Err(Rejection::GameOver);
        }
        let colour = self.colour_of(player).ok_or(Rejection::NotAPlayer)?;
        if colour.as_side() != self.clock.turn() {
            return Err(Rejection::NotYourTurn);
        }

        // The clock is checked before the move, not after: a move that arrives
        // after the flag has fallen never happened, however legal it was.
        if let Err(ClockError::Flagged(side)) = self.clock.on_move(now_ms) {
            self.result = Some(match side {
                Side::White => GameResult::BlackWins(Termination::Timeout),
                Side::Black => GameResult::WhiteWins(Termination::Timeout),
            });
            return Err(Rejection::GameOver);
        }

        let played = match self.game.play_uci(uci) {
            Ok(played) => played,
            Err(error) => {
                // The clock has already been advanced, and that is deliberate:
                // the time spent thinking about an illegal move is still spent.
                // Only the move is rejected.
                return Err(match error {
                    MoveError::GameOver => Rejection::GameOver,
                    other => Rejection::Illegal(other.to_string()),
                });
            }
        };

        self.result = terminal_result(played.status);

        Ok(Applied {
            uci: played.uci,
            san: played.san,
            fen: played.fen_after,
            white_ms: self.clock.remaining_ms(Side::White, now_ms),
            black_ms: self.clock.remaining_ms(Side::Black, now_ms),
            result: self.result,
        })
    }

    /// Ends the game if the side to move has run out of time.
    ///
    /// Called on a timer as well as on every message, because a player who
    /// simply stops sending anything must still lose on time.
    pub fn check_flag(&mut self, now_ms: u64) -> Option<GameResult> {
        if self.result.is_some() {
            return self.result;
        }
        let flagged = self.clock.flagged(now_ms)?;
        self.result = Some(match flagged {
            Side::White => GameResult::BlackWins(Termination::Timeout),
            Side::Black => GameResult::WhiteWins(Termination::Timeout),
        });
        self.result
    }

    /// # Errors
    /// If the player is not in this game, or it is already over.
    pub fn resign(&mut self, player: Uuid) -> Result<GameResult, Rejection> {
        if self.result.is_some() {
            return Err(Rejection::GameOver);
        }
        let colour = self.colour_of(player).ok_or(Rejection::NotAPlayer)?;
        let result = match colour {
            Colour::White => GameResult::BlackWins(Termination::Resignation),
            Colour::Black => GameResult::WhiteWins(Termination::Resignation),
        };
        self.result = Some(result);
        Ok(result)
    }

    /// Both players agreed. The caller is responsible for having collected both
    /// halves of that agreement.
    pub fn agree_draw(&mut self) -> Result<GameResult, Rejection> {
        if self.result.is_some() {
            return Err(Rejection::GameOver);
        }
        let result = GameResult::Draw(Termination::Agreement);
        self.result = Some(result);
        Ok(result)
    }

    /// A player failed to come back inside the grace period.
    pub fn abandon(&mut self, player: Uuid) -> Result<GameResult, Rejection> {
        if self.result.is_some() {
            return Err(Rejection::GameOver);
        }
        let colour = self.colour_of(player).ok_or(Rejection::NotAPlayer)?;
        let result = match colour {
            Colour::White => GameResult::BlackWins(Termination::Abandoned),
            Colour::Black => GameResult::WhiteWins(Termination::Abandoned),
        };
        self.result = Some(result);
        Ok(result)
    }
}

fn terminal_result(status: Status) -> Option<GameResult> {
    if let Some(winner) = status.winner() {
        return Some(match winner {
            Side::White => GameResult::WhiteWins(Termination::Checkmate),
            Side::Black => GameResult::BlackWins(Termination::Checkmate),
        });
    }
    match status {
        Status::Stalemate => Some(GameResult::Draw(Termination::Stalemate)),
        Status::InsufficientMaterial => Some(GameResult::Draw(Termination::InsufficientMaterial)),
        Status::SeventyFiveMoveRule => Some(GameResult::Draw(Termination::SeventyFiveMoveRule)),
        Status::FivefoldRepetition => Some(GameResult::Draw(Termination::FivefoldRepetition)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: u128 = 1;
    const BLACK: u128 = 2;

    fn room() -> GameRoom {
        GameRoom::new(
            Uuid::from_u128(99),
            Uuid::from_u128(WHITE),
            Uuid::from_u128(BLACK),
            "3+2",
            0,
        )
        .unwrap()
    }

    fn white() -> Uuid {
        Uuid::from_u128(WHITE)
    }
    fn black() -> Uuid {
        Uuid::from_u128(BLACK)
    }

    #[test]
    fn time_controls_are_parsed_or_refused() {
        assert_eq!(parse_time_control("3+2"), Some((180_000, 2_000)));
        assert_eq!(parse_time_control("1+0"), Some((60_000, 0)));
        assert_eq!(parse_time_control("15+10"), Some((900_000, 10_000)));
        assert_eq!(
            parse_time_control("0+0"),
            None,
            "a game with no time is a bug"
        );
        assert_eq!(parse_time_control("blitz"), None);
        assert_eq!(parse_time_control("3"), None);
    }

    #[test]
    fn a_legal_move_by_the_right_player_is_applied() {
        let mut room = room();
        let applied = room.play(white(), "e2e4", 1_000).unwrap();
        assert_eq!(applied.san, "e4");
        assert!(applied.fen.contains(" b "));
        assert_eq!(applied.result, None);
    }

    #[test]
    fn moving_out_of_turn_is_refused() {
        let mut room = room();
        assert_eq!(
            room.play(black(), "e7e5", 1_000),
            Err(Rejection::NotYourTurn)
        );
        // Nothing happened, so White is still to move.
        assert!(room.play(white(), "e2e4", 1_100).is_ok());
    }

    #[test]
    fn a_stranger_cannot_move_in_someone_elses_game() {
        let mut room = room();
        assert_eq!(
            room.play(Uuid::from_u128(999), "e2e4", 1_000),
            Err(Rejection::NotAPlayer)
        );
    }

    #[test]
    fn an_illegal_move_is_refused_and_the_board_is_untouched() {
        let mut room = room();
        let before = room.fen();
        assert!(matches!(
            room.play(white(), "e2e5", 1_000),
            Err(Rejection::Illegal(_))
        ));
        assert_eq!(room.fen(), before);
        assert!(room.history().is_empty());
    }

    #[test]
    fn the_increment_is_added_after_the_move() {
        let mut room = room();
        // Two seconds of thought in a 3+2 game costs nothing net.
        let applied = room.play(white(), "e2e4", 2_000).unwrap();
        assert_eq!(applied.white_ms, 180_000);
        assert_eq!(applied.black_ms, 180_000);
    }

    #[test]
    fn the_running_clock_counts_down_and_the_idle_one_does_not() {
        let mut room = room();
        room.play(white(), "e2e4", 1_000).unwrap();
        // Black has now been thinking for four seconds.
        assert_eq!(room.remaining_ms(Colour::Black, 5_000), 176_000);
        assert_eq!(room.remaining_ms(Colour::White, 5_000), 181_000);
    }

    #[test]
    fn a_player_who_stops_sending_anything_still_loses_on_time() {
        // This is why the flag is checked on a timer and not only on messages:
        // the cheapest way to avoid losing would otherwise be to go quiet.
        let mut room = GameRoom::new(Uuid::from_u128(99), white(), black(), "1+0", 0).unwrap();
        assert_eq!(room.check_flag(30_000), None);
        assert_eq!(
            room.check_flag(60_001),
            Some(GameResult::BlackWins(Termination::Timeout))
        );
    }

    #[test]
    fn a_move_arriving_after_the_flag_never_happened() {
        let mut room = GameRoom::new(Uuid::from_u128(99), white(), black(), "1+0", 0).unwrap();
        assert_eq!(room.play(white(), "e2e4", 61_000), Err(Rejection::GameOver));
        assert_eq!(
            room.result(),
            Some(GameResult::BlackWins(Termination::Timeout)),
            "however legal the move was"
        );
        assert!(room.history().is_empty());
    }

    #[test]
    fn checkmate_ends_the_game() {
        let mut room = room();
        for (i, uci) in ["f2f3", "e7e5", "g2g4", "d8h4"].iter().enumerate() {
            let player = if i % 2 == 0 { white() } else { black() };
            let applied = room.play(player, uci, (i as u64 + 1) * 1_000).unwrap();
            if i == 3 {
                assert_eq!(
                    applied.result,
                    Some(GameResult::BlackWins(Termination::Checkmate))
                );
            }
        }
        assert_eq!(room.play(white(), "e1f2", 9_000), Err(Rejection::GameOver));
    }

    #[test]
    fn resigning_hands_the_game_to_the_opponent() {
        let mut room = room();
        assert_eq!(
            room.resign(white()).unwrap(),
            GameResult::BlackWins(Termination::Resignation)
        );
        assert_eq!(room.resign(black()), Err(Rejection::GameOver));
    }

    #[test]
    fn abandoning_after_the_grace_period_loses() {
        let mut room = room();
        assert_eq!(
            room.abandon(black()).unwrap(),
            GameResult::WhiteWins(Termination::Abandoned)
        );
    }

    #[test]
    fn an_agreed_draw_is_a_draw() {
        let mut room = room();
        room.play(white(), "e2e4", 1_000).unwrap();
        assert_eq!(
            room.agree_draw().unwrap(),
            GameResult::Draw(Termination::Agreement)
        );
    }

    #[test]
    fn colours_are_reported_for_players_and_nobody_else() {
        let room = room();
        assert_eq!(room.colour_of(white()), Some(Colour::White));
        assert_eq!(room.colour_of(black()), Some(Colour::Black));
        assert_eq!(room.colour_of(Uuid::from_u128(3)), None);
    }
}
