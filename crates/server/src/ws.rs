//! The WebSocket gateway.
//!
//! A thin adapter over [`Hub`]: authenticate, translate messages, fan out.
//! All the rules live in the hub, which is why this file has no tests of its
//! own worth writing and the hub has thirteen.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use crate::api::AppState;
use crate::config::{self, Gate, Platform};
use crate::game::hub::{Event, Hub, Outbound, now_ms};
use crate::game::room::Colour;
use crate::store;

/// Application close codes, so the client can tell "update me" from "sign in
/// again" from "the network died". A generic close cannot express any of that.
pub mod close_code {
    pub const PROTOCOL_TOO_OLD: u16 = 4001;
    pub const AUTH_EXPIRED: u16 = 4002;
    pub const ACCOUNT_RESTRICTED: u16 = 4003;
    pub const ATTESTATION_FAILED: u16 = 4004;
}

#[derive(Debug, Deserialize)]
pub struct Connect {
    pub token: String,
    pub platform: Option<String>,
    pub build: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Inbound {
    QueueJoin {
        time_control: String,
    },
    QueueLeave,
    MoveMake {
        game_id: Uuid,
        uci: String,
        seq: u64,
    },
    Resign {
        game_id: Uuid,
    },
    StateRequest,
    Ping,
}

#[derive(Debug, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Wire {
    MatchFound {
        game_id: Uuid,
        your_colour: &'static str,
        opponent: Uuid,
        time_control: String,
        white_ms: u64,
        black_ms: u64,
    },
    MoveApplied {
        game_id: Uuid,
        uci: String,
        san: String,
        fen: String,
        white_ms: u64,
        black_ms: u64,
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
        result: String,
        reason: String,
    },
    StateResume {
        game_id: Uuid,
        fen: String,
        history: Vec<String>,
        white_ms: u64,
        black_ms: u64,
        your_colour: &'static str,
    },
    OfferBotGame,
    OpponentDisconnected {
        game_id: Uuid,
        grace_seconds: u64,
    },
    OpponentReconnected {
        game_id: Uuid,
    },
    Pong,
}

fn colour_name(colour: Colour) -> &'static str {
    match colour {
        Colour::White => "white",
        Colour::Black => "black",
    }
}

fn to_wire(event: Event) -> Wire {
    match event {
        Event::MatchFound {
            game_id,
            your_colour,
            opponent,
            time_control,
            white_ms,
            black_ms,
        } => Wire::MatchFound {
            game_id,
            your_colour: colour_name(your_colour),
            opponent,
            time_control,
            white_ms,
            black_ms,
        },
        Event::MoveApplied { game_id, applied } => Wire::MoveApplied {
            game_id,
            uci: applied.uci.clone(),
            san: applied.san.clone(),
            fen: applied.fen.clone(),
            white_ms: applied.white_ms,
            black_ms: applied.black_ms,
        },
        Event::MoveRejected {
            game_id,
            seq,
            reason,
        } => Wire::MoveRejected {
            game_id,
            seq,
            reason,
        },
        Event::ClockSync {
            game_id,
            white_ms,
            black_ms,
        } => Wire::ClockSync {
            game_id,
            white_ms,
            black_ms,
        },
        Event::GameOver { game_id, result } => {
            let (outcome, reason) = describe(result);
            Wire::GameOver {
                game_id,
                result: outcome.to_owned(),
                reason: reason.to_owned(),
            }
        }
        Event::StateResume {
            game_id,
            fen,
            history,
            white_ms,
            black_ms,
            your_colour,
        } => Wire::StateResume {
            game_id,
            fen,
            history,
            white_ms,
            black_ms,
            your_colour: colour_name(your_colour),
        },
        Event::OfferBotGame { .. } => Wire::OfferBotGame,
        Event::OpponentDisconnected {
            game_id,
            grace_seconds,
        } => Wire::OpponentDisconnected {
            game_id,
            grace_seconds,
        },
        Event::OpponentReconnected { game_id } => Wire::OpponentReconnected { game_id },
    }
}

fn describe(result: crate::game::room::GameResult) -> (&'static str, &'static str) {
    use crate::game::room::{GameResult, Termination};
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

/// Everyone currently connected, so the hub's outbound messages can be routed.
#[derive(Default)]
pub struct Connections(Mutex<HashMap<Uuid, mpsc::UnboundedSender<Wire>>>);

impl Connections {
    async fn add(&self, player: Uuid, tx: mpsc::UnboundedSender<Wire>) {
        self.0.lock().await.insert(player, tx);
    }

    async fn remove(&self, player: Uuid) {
        self.0.lock().await.remove(&player);
    }

    async fn send(&self, player: Uuid, message: Wire) {
        if let Some(tx) = self.0.lock().await.get(&player) {
            let _ = tx.send(message);
        }
    }

    async fn deliver(&self, outbound: Vec<Outbound>) {
        let connections = self.0.lock().await;
        for message in outbound {
            if let Some(tx) = connections.get(&message.to) {
                // A closed channel means they went away between the hub
                // deciding and us delivering, which is normal.
                let _ = tx.send(to_wire(message.message));
            }
        }
    }
}

#[derive(Clone)]
pub struct Live {
    pub hub: Arc<Mutex<Hub>>,
    pub connections: Arc<Connections>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            hub: Arc::new(Mutex::new(Hub::new())),
            connections: Arc::new(Connections::default()),
        }
    }
}

/// Upgrades a connection, having first decided whether we will talk to it.
pub async fn handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Query(connect): Query<Connect>,
) -> Response {
    // The version gate is enforced here as well as on REST: a client too old for
    // the protocol must not be able to reach the game loop at all.
    if let (Some(platform), Some(build)) = (
        connect.platform.as_deref().and_then(Platform::parse),
        connect.build,
    ) {
        let document = store::load_config(&state.db).await.unwrap_or_default();
        if config::gate(&document, platform, build) == Gate::UpdateRequired {
            return ws.on_upgrade(move |socket| async move {
                close_with(socket, close_code::PROTOCOL_TOO_OLD, "update required").await;
            });
        }
    }

    let Ok(claims) = state.jwt.verify_access(&connect.token) else {
        return ws.on_upgrade(move |socket| async move {
            close_with(socket, close_code::AUTH_EXPIRED, "sign in again").await;
        });
    };

    ws.on_upgrade(move |socket| serve(socket, state, claims.sub))
}

async fn close_with(mut socket: WebSocket, code: u16, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

async fn serve(socket: WebSocket, state: AppState, player: Uuid) {
    let (mut sink, mut stream) = {
        use futures_util::StreamExt as _;
        socket.split()
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<Wire>();
    state.live.connections.add(player, tx).await;

    // Anything already in progress is resumed before the first client message,
    // so a reconnect redraws the board without having to ask.
    let resumed = state.live.hub.lock().await.resume(player, now_ms());
    state.live.connections.deliver(resumed).await;

    let writer = tokio::spawn(async move {
        use futures_util::SinkExt as _;
        while let Some(message) = rx.recv().await {
            let Ok(text) = serde_json::to_string(&message) else {
                continue;
            };
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    {
        use futures_util::StreamExt as _;
        while let Some(Ok(message)) = stream.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            let Ok(inbound) = serde_json::from_str::<Inbound>(&text) else {
                continue; // unknown messages are ignored, not fatal
            };
            // Ping is a transport concern and never reaches the hub: the game
            // has no opinion about keepalives.
            if matches!(inbound, Inbound::Ping) {
                state.live.connections.send(player, Wire::Pong).await;
                continue;
            }
            let outbound = handle(&state, player, inbound).await;
            state.live.connections.deliver(outbound).await;
        }
    }

    writer.abort();
    state.live.connections.remove(player).await;
    let notices = state.live.hub.lock().await.disconnected(player, now_ms());
    state.live.connections.deliver(notices).await;
}

async fn handle(state: &AppState, player: Uuid, inbound: Inbound) -> Vec<Outbound> {
    let now = now_ms();

    // Looked up before taking the hub lock: a database round trip is not
    // something to hold a global mutex across.
    let avoid = if matches!(inbound, Inbound::QueueJoin { .. }) {
        store::unmatchable(&state.db, player)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut hub = state.live.hub.lock().await;
    match inbound {
        Inbound::QueueJoin { time_control } => {
            // Rating lookup belongs here once ratings are persisted per player;
            // until then everybody queues at the provisional default.
            // Colour is a coin flip, not a function of the clock: deriving it
            // from the timestamp would make it predictable, and predictable
            // colours are worth a few rating points to anyone who notices.
            hub.queue_avoiding(
                player,
                1500.0,
                &time_control,
                now,
                rand::random::<bool>(),
                &avoid,
            )
        }
        Inbound::QueueLeave => {
            hub.leave_queue(player);
            Vec::new()
        }
        Inbound::MoveMake { game_id, uci, seq } => hub.play(player, game_id, &uci, seq, now),
        Inbound::Resign { game_id } => hub.resign(player, game_id),
        Inbound::StateRequest => hub.resume(player, now),
        // Handled before dispatch; see serve().
        Inbound::Ping => Vec::new(),
    }
}
