//! Authoritative game state: legality, history and termination.
//!
//! This is the server's board. The Flutter client keeps its own copy (dartchess)
//! purely to draw legal-move affordances; anything this module rejects is
//! rejected for real, whatever the client believed.

use std::collections::HashMap;

use shakmaty::fen::{Epd, Fen};
use shakmaty::san::SanPlus;
use shakmaty::uci::UciMove;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Position};

use crate::clock::Side;

/// shakmaty's colour, in this crate's own vocabulary.
///
/// Callers outside chess-core should never need to name a shakmaty type: the
/// whole point of this crate is that the rules library behind it can change.
fn side_of(colour: Color) -> Side {
    match colour {
        Color::White => Side::White,
        Color::Black => Side::Black,
    }
}

/// How a game ended, or that it has not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ongoing,
    Checkmate {
        winner: Color,
    },
    Stalemate,
    InsufficientMaterial,
    SeventyFiveMoveRule,
    FivefoldRepetition,
    /// Claimable by a player rather than automatic.
    ThreefoldRepetitionAvailable,
}

impl Status {
    /// Who won, if anybody, in this crate's own vocabulary.
    #[must_use]
    pub fn winner(self) -> Option<Side> {
        match self {
            Status::Checkmate { winner } => Some(side_of(winner)),
            _ => None,
        }
    }

    /// True for a finished game that nobody won.
    #[must_use]
    pub fn is_draw(self) -> bool {
        matches!(
            self,
            Status::Stalemate
                | Status::InsufficientMaterial
                | Status::SeventyFiveMoveRule
                | Status::FivefoldRepetition
        )
    }

    /// A stable, language-neutral label used by the conformance corpus so the
    /// Dart client can be checked against the same expectations. Changing these
    /// strings breaks the corpus on purpose — regenerate it deliberately.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Status::Ongoing => "ongoing",
            Status::Checkmate {
                winner: Color::White,
            } => "checkmate_white",
            Status::Checkmate {
                winner: Color::Black,
            } => "checkmate_black",
            Status::Stalemate => "stalemate",
            Status::InsufficientMaterial => "insufficient_material",
            Status::SeventyFiveMoveRule => "seventy_five_move_rule",
            Status::FivefoldRepetition => "fivefold_repetition",
            Status::ThreefoldRepetitionAvailable => "threefold_repetition_available",
        }
    }

    #[must_use]
    pub fn is_over(self) -> bool {
        !matches!(self, Status::Ongoing | Status::ThreefoldRepetitionAvailable)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{fen}` is not a position we can play from: {reason}")]
pub struct FenError {
    pub fen: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MoveError {
    #[error("`{0}` is not valid UCI notation")]
    Malformed(String),
    #[error("`{0}` is not legal in this position")]
    Illegal(String),
    #[error("the game is already over")]
    GameOver,
}

/// A move that was accepted, with everything the wire protocol needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayedMove {
    pub uci: String,
    pub san: String,
    pub fen_after: String,
    pub status: Status,
}

/// A chess game with full history, suitable for replay after reconnect.
#[derive(Debug, Clone)]
pub struct Game {
    position: Chess,
    /// Every move played, in UCI, for replay and PGN export.
    history: Vec<String>,
    /// SAN alongside UCI, captured at play time when the position was still legal.
    san_history: Vec<String>,
    /// Repetition counts keyed on EPD, which encodes exactly the four things
    /// that make two positions "the same" for repetition: pieces, side to move,
    /// castling rights and en passant possibility.
    seen: HashMap<String, u8>,
}

impl Default for Game {
    fn default() -> Self {
        Self::new()
    }
}

impl Game {
    #[must_use]
    pub fn new() -> Self {
        let position = Chess::default();
        let mut game = Self {
            position,
            history: Vec::new(),
            san_history: Vec::new(),
            seen: HashMap::new(),
        };
        game.record_repetition();
        game
    }

    /// Load a position from FEN. Repetition history starts empty, so a game
    /// resumed this way cannot claim a threefold that happened before the FEN
    /// was taken — which is correct, since the FEN does not carry that history.
    ///
    /// # Errors
    /// [`FenError`] if the FEN is malformed or describes an unplayable position
    /// (no king, side not to move already in check, and so on).
    pub fn from_fen(fen: &str) -> Result<Self, FenError> {
        let parsed = Fen::from_ascii(fen.as_bytes()).map_err(|e| FenError {
            fen: fen.to_owned(),
            reason: e.to_string(),
        })?;
        let position: Chess =
            parsed
                .into_position(CastlingMode::Standard)
                .map_err(|e| FenError {
                    fen: fen.to_owned(),
                    reason: e.to_string(),
                })?;
        let mut game = Self {
            position,
            history: Vec::new(),
            san_history: Vec::new(),
            seen: HashMap::new(),
        };
        game.record_repetition();
        Ok(game)
    }

    /// Current position as a FEN string.
    #[must_use]
    pub fn fen(&self) -> String {
        Fen::from_position(&self.position, EnPassantMode::Legal).to_string()
    }

    #[must_use]
    pub fn turn(&self) -> Color {
        self.position.turn()
    }

    /// Whose move it is, in this crate's own vocabulary.
    #[must_use]
    pub fn side_to_move(&self) -> Side {
        side_of(self.position.turn())
    }

    #[must_use]
    pub fn history_uci(&self) -> &[String] {
        &self.history
    }

    #[must_use]
    pub fn history_san(&self) -> &[String] {
        &self.san_history
    }

    /// Every legal move in UCI notation, for the client's move-dot affordances
    /// and for engine plumbing.
    #[must_use]
    pub fn legal_moves_uci(&self) -> Vec<String> {
        self.position
            .legal_moves()
            .iter()
            .map(|m| m.to_uci(CastlingMode::Standard).to_string())
            .collect()
    }

    /// Apply a move given in UCI notation (`e2e4`, `e7e8q`, `e1g1` for castling).
    ///
    /// # Errors
    /// [`MoveError`] if the string is malformed, the move is illegal in this
    /// position, or the game has already ended. The game is left untouched on
    /// every error path.
    pub fn play_uci(&mut self, uci: &str) -> Result<PlayedMove, MoveError> {
        if self.status().is_over() {
            return Err(MoveError::GameOver);
        }

        let parsed = UciMove::from_ascii(uci.as_bytes())
            .map_err(|_| MoveError::Malformed(uci.to_owned()))?;
        let mv = parsed
            .to_move(&self.position)
            .map_err(|_| MoveError::Illegal(uci.to_owned()))?;

        // Both must be produced against the position *before* the move:
        // SAN is only meaningful relative to what else was legal, and the
        // canonical UCI is read off the move itself.
        let canonical = mv.to_uci(CastlingMode::Standard).to_string();
        let san = SanPlus::from_move(self.position.clone(), mv).to_string();

        self.position.play_unchecked(mv);
        self.record_repetition();
        self.history.push(canonical.clone());
        self.san_history.push(san.clone());

        Ok(PlayedMove {
            uci: canonical,
            san,
            fen_after: self.fen(),
            status: self.status(),
        })
    }

    /// Termination state of the current position.
    #[must_use]
    pub fn status(&self) -> Status {
        if self.position.is_checkmate() {
            return Status::Checkmate {
                winner: !self.position.turn(),
            };
        }
        if self.position.is_stalemate() {
            return Status::Stalemate;
        }
        if self.position.is_insufficient_material() {
            return Status::InsufficientMaterial;
        }
        match self.repetition_count() {
            n if n >= 5 => return Status::FivefoldRepetition,
            n if n >= 3 => return Status::ThreefoldRepetitionAvailable,
            _ => {}
        }
        if self.position.halfmoves() >= 150 {
            return Status::SeventyFiveMoveRule;
        }
        Status::Ongoing
    }

    fn repetition_key(&self) -> String {
        Epd::from_position(&self.position, EnPassantMode::Legal).to_string()
    }

    fn repetition_count(&self) -> u8 {
        self.seen.get(&self.repetition_key()).copied().unwrap_or(0)
    }

    fn record_repetition(&mut self) {
        let key = self.repetition_key();
        *self.seen.entry(key).or_insert(0) += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    #[test]
    fn a_new_game_is_the_start_position_with_twenty_legal_moves() {
        let g = Game::new();
        assert_eq!(g.fen(), START_FEN);
        assert_eq!(g.legal_moves_uci().len(), 20);
        assert_eq!(g.status(), Status::Ongoing);
    }

    #[test]
    fn playing_a_move_updates_fen_history_and_san() {
        let mut g = Game::new();
        let played = g.play_uci("e2e4").unwrap();
        assert_eq!(played.uci, "e2e4");
        assert_eq!(played.san, "e4");
        assert_eq!(g.history_uci(), ["e2e4"]);
        assert!(
            g.fen()
                .starts_with("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b")
        );
    }

    #[test]
    fn illegal_and_malformed_moves_are_rejected_without_mutating() {
        let mut g = Game::new();
        assert_eq!(
            g.play_uci("e2e5"),
            Err(MoveError::Illegal("e2e5".into())),
            "e2e5 is not a legal pawn move"
        );
        assert!(matches!(g.play_uci("hello"), Err(MoveError::Malformed(_))));
        assert_eq!(
            g.fen(),
            START_FEN,
            "rejected moves must not change the board"
        );
        assert!(g.history_uci().is_empty());
    }

    #[test]
    fn fools_mate_is_detected_as_checkmate() {
        let mut g = Game::new();
        for m in ["f2f3", "e7e5", "g2g4", "d8h4"] {
            g.play_uci(m).unwrap();
        }
        assert_eq!(
            g.status(),
            Status::Checkmate {
                winner: Color::Black
            }
        );
        assert_eq!(g.play_uci("e1f2"), Err(MoveError::GameOver));
    }

    #[test]
    fn castling_is_expressed_as_a_king_move_in_uci() {
        let mut g = Game::new();
        for m in ["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5"] {
            g.play_uci(m).unwrap();
        }
        let castle = g.play_uci("e1g1").unwrap();
        assert_eq!(castle.san, "O-O");
    }

    #[test]
    fn promotion_round_trips_through_uci() {
        let mut g = Game::new();
        // Walk a white pawn to a7. a8 still holds the rook, so the push is
        // blocked and the promotion has to come from capturing the b8 knight.
        for m in [
            "a2a4", "b7b5", "a4b5", "a7a6", "b5a6", "g8f6", "a6a7", "f6g8",
        ] {
            g.play_uci(m).unwrap();
        }
        let promo = g.play_uci("a7b8q").unwrap();
        assert_eq!(
            promo.uci, "a7b8q",
            "the promotion piece belongs in the UCI string"
        );
        assert!(
            promo.san.contains("=Q"),
            "SAN should name the promotion piece: {}",
            promo.san
        );
    }

    /// Shuffling knights back to the start position three times is the classic
    /// repetition case, and the one most implementations get subtly wrong.
    #[test]
    fn threefold_repetition_becomes_claimable() {
        let mut g = Game::new();
        for _ in 0..2 {
            for m in ["g1f3", "g8f6", "f3g1", "f6g8"] {
                g.play_uci(m).unwrap();
            }
        }
        assert_eq!(g.status(), Status::ThreefoldRepetitionAvailable);
        assert!(
            !g.status().is_over(),
            "threefold is claimable, not automatic"
        );
    }

    #[test]
    fn every_legal_move_reported_is_actually_playable() {
        let mut g = Game::new();
        for m in ["e2e4", "c7c5", "g1f3", "d7d6"] {
            g.play_uci(m).unwrap();
        }
        for uci in g.legal_moves_uci() {
            let mut probe = g.clone();
            probe
                .play_uci(&uci)
                .unwrap_or_else(|e| panic!("legal_moves_uci offered unplayable {uci}: {e}"));
        }
    }
}
