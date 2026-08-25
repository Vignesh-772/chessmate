//! The ChessMate WebSocket protocol.
//!
//! These types are the contract between the server and the Flutter client. The
//! client hand-writes its Dart equivalents; `tests/golden.rs` pins the JSON
//! encoding so a change here that would silently break the client fails CI
//! instead. See `docs/adr/0003-two-chess-implementations.md`.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// WebSocket close codes in the application range (4000-4999).
///
/// These exist so the client can tell "you must update" from "your session
/// expired" from "the network died", which a generic close cannot express.
pub mod close_code {
    /// Client build is below the server's supported floor. Show the blocking
    /// update screen. This is the *enforcement* half of the version gate; the
    /// in-app popup is only the UX half and a forked client can ignore it.
    pub const PROTOCOL_TOO_OLD: u16 = 4001;
    /// Access token expired or invalid. Refresh and reconnect.
    pub const AUTH_EXPIRED: u16 = 4002;
    /// Account restricted by moderation. Do not auto-retry.
    pub const ACCOUNT_RESTRICTED: u16 = 4003;
    /// Play Integrity / App Attest check failed. Offline and unrated play
    /// remain available; rated play does not.
    pub const ATTESTATION_FAILED: u16 = 4004;
}

/// Messages the client sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMessage {
    QueueJoin {
        time_control: String,
    },
    QueueLeave,
    /// `seq` lets the server ignore duplicates from a flaky connection and lets
    /// the client match a rejection back to its optimistic move.
    MoveMake {
        game_id: Uuid,
        uci: String,
        seq: u64,
    },
    DrawOffer {
        game_id: Uuid,
    },
    TakebackOffer {
        game_id: Uuid,
    },
    Resign {
        game_id: Uuid,
    },
    ChatSend {
        game_id: Uuid,
        body: String,
    },
    /// Sent on reconnect to ask for a full replay.
    StateRequest {
        game_id: Uuid,
    },
}

/// Messages the server sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMessage {
    MatchFound {
        game_id: Uuid,
        your_colour: Colour,
        opponent: PlayerSummary,
        time_control: String,
        /// LiveKit join token, audio-only, scoped to this game's room.
        voice_token: Option<String>,
    },
    MoveApplied {
        game_id: Uuid,
        uci: String,
        san: String,
        fen: String,
        clocks: Clocks,
    },
    MoveRejected {
        game_id: Uuid,
        /// Echoes `ClientMessage::MoveMake::seq` so the client knows which
        /// optimistic move to roll back.
        seq: u64,
        reason: String,
    },
    ClockSync {
        game_id: Uuid,
        clocks: Clocks,
    },
    GameOver {
        game_id: Uuid,
        result: GameResult,
        reason: String,
        rating_delta: Option<i32>,
    },
    StateResume {
        game_id: Uuid,
        fen: String,
        history_uci: Vec<String>,
        clocks: Clocks,
    },
    ChatReceived {
        game_id: Uuid,
        from: Uuid,
        body: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Colour {
    White,
    Black,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameResult {
    WhiteWins,
    BlackWins,
    Draw,
}

/// Authoritative remaining time. The client counts down locally for smoothness
/// and hard-corrects to these values on every message that carries them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clocks {
    pub white_ms: u64,
    pub black_ms: u64,
    /// Server time when these values were computed, so the client can account
    /// for transit delay instead of assuming zero.
    pub as_of_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerSummary {
    pub id: Uuid,
    pub display_name: String,
    pub rating: u16,
    /// True when the rating is still provisional under Glicko-2, so the client
    /// can show it with a "?" rather than implying false precision.
    pub provisional: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_messages_are_externally_tagged_on_t() {
        let m = ClientMessage::QueueJoin {
            time_control: "3+2".into(),
        };
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(json, r#"{"t":"queue_join","time_control":"3+2"}"#);
    }

    #[test]
    fn unit_variants_still_carry_their_tag() {
        let json = serde_json::to_string(&ClientMessage::QueueLeave).unwrap();
        assert_eq!(json, r#"{"t":"queue_leave"}"#);
    }

    #[test]
    fn every_message_round_trips() {
        let msgs = vec![
            ClientMessage::QueueLeave,
            ClientMessage::MoveMake {
                game_id: Uuid::nil(),
                uci: "e2e4".into(),
                seq: 1,
            },
            ClientMessage::ChatSend {
                game_id: Uuid::nil(),
                body: "gg".into(),
            },
        ];
        for m in msgs {
            let json = serde_json::to_string(&m).unwrap();
            let back: ClientMessage = serde_json::from_str(&json).unwrap();
            assert_eq!(m, back, "round trip changed the message");
        }
    }

    #[test]
    fn colour_encodes_lowercase_for_the_dart_client() {
        assert_eq!(serde_json::to_string(&Colour::White).unwrap(), r#""white""#);
        assert_eq!(
            serde_json::to_string(&GameResult::WhiteWins).unwrap(),
            r#""white_wins""#
        );
    }
}
