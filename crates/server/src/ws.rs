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
use crate::game::room::{Colour, describe};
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
        tournament: Option<Uuid>,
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
    /// Sent to each player after a rated game has been settled.
    ///
    /// Separate from `GameOver` on purpose: the result is known the instant the
    /// game ends, but the rating is not known until it has been written. Making
    /// game-over wait on a database round trip would put a write on the path of
    /// every checkmate, and a failed write would mean nobody is ever told they
    /// lost.
    RatingUpdate {
        game_id: Uuid,
        speed: &'static str,
        rating: i32,
        delta: i32,
        provisional: bool,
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
            tournament,
        } => Wire::MatchFound {
            game_id,
            your_colour: colour_name(your_colour),
            opponent,
            time_control,
            white_ms,
            black_ms,
            tournament,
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

    /// Whether this player has a live socket right now.
    ///
    /// A private room is only worth starting if the host is still there; the
    /// alternative is a game that begins abandoned and ends sixty seconds later.
    pub async fn is_connected(&self, player: Uuid) -> bool {
        self.0.lock().await.contains_key(&player)
    }

    pub async fn deliver(&self, outbound: Vec<Outbound>) {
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
        let document = state.config.current().await;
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
            settle_finished(&state).await;
        }
    }

    writer.abort();
    state.live.connections.remove(player).await;
    let notices = state.live.hub.lock().await.disconnected(player, now_ms());
    state.live.connections.deliver(notices).await;
    settle_finished(&state).await;
}

/// Runs the hub's timed duties: flagging, abandonment and queue fallbacks.
///
/// Every one of these was implemented and unit-tested but never called, which
/// is a quiet and nasty failure mode: the server looks healthy, games are
/// played, and nobody ever loses on time or gets released from a game their
/// opponent walked away from. Nothing in a request path can do this job --
/// a clock running out is precisely the case where no message arrives.
///
/// One second is the coarsest tick that still flags fairly; a player whose
/// clock hits zero should not get an extra move because the sweep was slow.
pub fn spawn_caretaker(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(1));
        let mut tick: u64 = 0;
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let now = now_ms();
            let due = {
                let mut hub = state.live.hub.lock().await;
                let mut due = hub.sweep_clocks(now);
                due.extend(hub.sweep_abandoned(now));
                due.extend(hub.stale_queues(now));
                due
            };
            if !due.is_empty() {
                state.live.connections.deliver(due).await;
            }
            settle_finished(&state).await;

            // Arena work touches the database, so it runs on a slower beat than
            // the clocks do. Three seconds is well inside the time it takes a
            // player to notice they are between games.
            tick = tick.wrapping_add(1);
            if tick.is_multiple_of(3) {
                run_arenas(&state).await;
            }
        }
    });
}

/// Moves arenas through their lifecycle and pairs whoever is free.
///
/// Arena pairing is ordinary matchmaking over a smaller pool: players are
/// listed by score, so leaders meet leaders and the top board means something.
async fn run_arenas(state: &AppState) {
    let _ = store::expire_rooms(&state.db).await;

    let running = match store::advance_tournaments(&state.db).await {
        Ok(running) => running,
        Err(error) => {
            tracing::warn!(%error, "could not advance tournaments");
            return;
        }
    };

    for tournament in running {
        let Ok(candidates) = store::arena_candidates(&state.db, tournament).await else {
            continue;
        };

        // Only players who are actually here. Somebody who joined an arena and
        // closed the app must not be paired into a game they will lose on time.
        let mut free = Vec::new();
        for player in candidates {
            if state.live.connections.is_connected(player).await
                && !state.live.hub.lock().await.is_playing(player)
            {
                free.push(player);
            }
        }

        for pair in free.chunks(2) {
            let [a, b] = pair else { continue };
            let (white, black) = if rand::random::<bool>() {
                (*a, *b)
            } else {
                (*b, *a)
            };
            let time_control = match store::tournament_time_control(&state.db, tournament).await {
                Ok(Some(control)) => control,
                _ => continue,
            };
            let started = {
                let mut hub = state.live.hub.lock().await;
                hub.start_game(
                    white,
                    black,
                    &time_control,
                    now_ms(),
                    crate::game::hub::GameMeta::arena(tournament),
                )
            };
            if started.is_empty() {
                continue;
            }
            // Marked as playing only once the game exists, so a failed start
            // does not strand two players out of the pairing pool.
            let _ = store::set_playing(&state.db, tournament, &[white, black], true).await;
            state.live.connections.deliver(started).await;
        }
    }
}

/// Archives and rates every game that has ended since the last call.
///
/// Runs after the outbound messages have gone out, never while the hub lock is
/// held: rating one game must not be able to stall every other game on the
/// server. A failed write is logged and dropped rather than retried -- the
/// players have their result, and a rating that is one game stale is a smaller
/// problem than a queue of retries backing up behind a broken database.
async fn settle_finished(state: &AppState) {
    let finished = state.live.hub.lock().await.take_finished();
    if finished.is_empty() {
        return;
    }
    // Read once per drain rather than per game. Failing open matters here as
    // much as anywhere: a config outage must not stop games being recorded.
    let ratings_on = state
        .config
        .current()
        .await
        .flag(crate::config::flag::RATINGS);

    for game in finished {
        let speed = crate::rating::speed(&game.time_control);
        // A game is still archived when ratings are off; it simply does not
        // move anybody's number. Refusing to record it would lose the game.
        match store::settle_game(&state.db, &game, game.meta.rated && ratings_on).await {
            Ok(settlement) => {
                if let Some(tournament) = game.meta.tournament
                    && let Err(error) = store::score_arena_game(&state.db, tournament, &game).await
                {
                    tracing::error!(%error, %tournament, "could not score arena game");
                }
                for change in [settlement.white, settlement.black] {
                    state
                        .live
                        .connections
                        .send(
                            change.user_id,
                            Wire::RatingUpdate {
                                game_id: game.game_id,
                                speed,
                                rating: change.after.round() as i32,
                                delta: change.delta().round() as i32,
                                provisional: change.provisional,
                            },
                        )
                        .await;
                }
            }
            Err(error) => {
                tracing::error!(%error, game_id = %game.game_id, "could not settle game");
            }
        }
    }
}

async fn handle(state: &AppState, player: Uuid, inbound: Inbound) -> Vec<Outbound> {
    let now = now_ms();

    // Looked up before taking the hub lock: a database round trip is not
    // something to hold a global mutex across.
    // Queueing is refused outright when online play is switched off. The
    // client hides the button, but an old build has never heard of the flag.
    if matches!(inbound, Inbound::QueueJoin { .. })
        && !state
            .config
            .current()
            .await
            .flag(crate::config::flag::ONLINE)
    {
        return Vec::new();
    }

    let (avoid, rating) = if let Inbound::QueueJoin { ref time_control } = inbound {
        let speed = crate::rating::speed(time_control);
        (
            store::unmatchable(&state.db, player)
                .await
                .unwrap_or_default(),
            // A lookup failure must not stop somebody playing; the provisional
            // default just means this one game is matched a little more loosely.
            store::rating_in(&state.db, player, speed)
                .await
                .map(|r| r.rating)
                .unwrap_or(1500.0),
        )
    } else {
        (Vec::new(), 1500.0)
    };

    let mut hub = state.live.hub.lock().await;
    match inbound {
        Inbound::QueueJoin { time_control } => {
            // Colour is a coin flip, not a function of the clock: deriving it
            // from the timestamp would make it predictable, and predictable
            // colours are worth a few rating points to anyone who notices.
            hub.queue_avoiding(
                player,
                rating,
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
