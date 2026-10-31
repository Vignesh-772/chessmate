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

/// One player, as the game screen shows them.
///
/// Sent with `MatchFound` and again with `StateResume`, because a client that
/// resumes after being killed never saw the match being made and would
/// otherwise put two anonymous clocks either side of the board.
#[derive(Debug, Clone, Serialize)]
pub struct WirePlayer {
    name: String,
    rating: u16,
    /// True while the rating is still provisional under Glicko-2, so the client
    /// can show it with a "?" rather than implying a precision it has not
    /// earned.
    provisional: bool,
}

impl WirePlayer {
    /// What the client is told when the lookup failed.
    ///
    /// A name it can print beats a header it cannot render: nobody should be
    /// unable to play because a display name did not load.
    fn unknown() -> Self {
        Self {
            name: "Player".to_owned(),
            rating: crate::rating::Rating::default().rating.round() as u16,
            provisional: true,
        }
    }
}

/// Both sides of one game, from one player's point of view.
pub struct Players {
    you: WirePlayer,
    opponent: WirePlayer,
}

#[derive(Debug, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Wire {
    MatchFound {
        game_id: Uuid,
        your_colour: &'static str,
        /// Kept as the bare id: the client uses it to block and report, which
        /// a display name cannot do.
        opponent: Uuid,
        time_control: String,
        white_ms: u64,
        black_ms: u64,
        tournament: Option<Uuid>,
        you: WirePlayer,
        opponent_profile: WirePlayer,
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
        opponent: Uuid,
        you: WirePlayer,
        opponent_profile: WirePlayer,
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

/// Maps one hub event to its wire form.
///
/// `players` is `Some` only for the two messages that introduce a game; the
/// hub cannot supply it because it is synchronous and knows nobody's name.
fn to_wire(event: Event, players: Option<Players>) -> Wire {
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
            you: players
                .as_ref()
                .map_or_else(WirePlayer::unknown, |p| p.you.clone()),
            opponent_profile: players
                .as_ref()
                .map_or_else(WirePlayer::unknown, |p| p.opponent.clone()),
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
            opponent,
            time_control: _,
        } => Wire::StateResume {
            game_id,
            fen,
            history,
            white_ms,
            black_ms,
            your_colour: colour_name(your_colour),
            opponent,
            you: players
                .as_ref()
                .map_or_else(WirePlayer::unknown, |p| p.you.clone()),
            opponent_profile: players
                .as_ref()
                .map_or_else(WirePlayer::unknown, |p| p.opponent.clone()),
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
///
/// Each socket is tagged with its own id. A phone that reconnects opens the
/// new socket before the old one is noticed dead, so the old socket's teardown
/// arrives *after* the new registration. Removing by player alone would
/// unregister the new socket, and the player would then receive nothing.
#[derive(Default)]
pub struct Connections(Mutex<HashMap<Uuid, (u64, mpsc::UnboundedSender<Wire>)>>);

static NEXT_SOCKET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Connections {
    /// Registers a socket, replacing any older one, and returns its id.
    async fn add(&self, player: Uuid, tx: mpsc::UnboundedSender<Wire>) -> u64 {
        let socket = NEXT_SOCKET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.0.lock().await.insert(player, (socket, tx));
        socket
    }

    /// Unregisters this socket if it is still the player's current one, and
    /// says whether it was. A socket already replaced removes nothing.
    async fn remove(&self, player: Uuid, socket: u64) -> bool {
        let mut connections = self.0.lock().await;
        if connections
            .get(&player)
            .is_some_and(|(id, _)| *id == socket)
        {
            connections.remove(&player);
            true
        } else {
            false
        }
    }

    async fn send(&self, player: Uuid, message: Wire) {
        if let Some((_, tx)) = self.0.lock().await.get(&player) {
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

    /// Fans finished wire messages out to their recipients.
    ///
    /// Takes already-translated messages rather than hub events so that the
    /// profile lookups in [`dispatch`] happen before this lock is taken: a
    /// database round trip is not something to hold a global mutex across.
    async fn deliver(&self, messages: Vec<(Uuid, Wire)>) {
        let connections = self.0.lock().await;
        for (to, message) in messages {
            if let Some((_, tx)) = connections.get(&to) {
                // A closed channel means they went away between the hub
                // deciding and us delivering, which is normal.
                let _ = tx.send(message);
            }
        }
    }
}

/// Looks up one player as the game screen shows them.
///
/// A failed lookup is not fatal. Nobody should be unable to play because a
/// display name did not load, so [`WirePlayer::unknown`] stands in.
async fn player_for(db: &sqlx::PgPool, id: Uuid, speed: &str) -> WirePlayer {
    let Ok(Some(user)) = store::user(db, id).await else {
        return WirePlayer::unknown();
    };
    let rating = store::rating_in(db, id, speed).await.ok();
    WirePlayer {
        name: user.display_name,
        rating: rating.map_or_else(|| WirePlayer::unknown().rating, |r| r.rating.round() as u16),
        provisional: rating.is_none_or(crate::rating::Rating::is_provisional),
    }
}

/// Both sides of one game, from one player's point of view.
async fn players_for(db: &sqlx::PgPool, you: Uuid, opponent: Uuid, time_control: &str) -> Players {
    // The rating shown is the one this game is played at. A player's blitz
    // number on a bullet game is a different figure about a different skill,
    // and showing it next to a bullet clock would be a quiet lie.
    let speed = crate::rating::speed(time_control);
    Players {
        you: player_for(db, you, speed).await,
        opponent: player_for(db, opponent, speed).await,
    }
}

/// Translates hub events and fans them out to their recipients.
///
/// The only place that turns an [`Event`] into a [`Wire`], so no caller can
/// forget the profile lookup that `MatchFound` and `StateResume` need. The
/// lookups happen here, before `deliver` takes the connection lock.
pub async fn dispatch(state: &AppState, outbound: Vec<Outbound>) {
    let mut messages = Vec::with_capacity(outbound.len());
    for out in outbound {
        let players = match &out.message {
            Event::MatchFound {
                opponent,
                time_control,
                ..
            }
            | Event::StateResume {
                opponent,
                time_control,
                ..
            } => Some(players_for(&state.db, out.to, *opponent, time_control).await),
            _ => None,
        };
        messages.push((out.to, to_wire(out.message, players)));
    }
    state.live.connections.deliver(messages).await;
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
    let socket = state.live.connections.add(player, tx).await;

    // Anything already in progress is resumed before the first client message,
    // so a reconnect redraws the board without having to ask.
    let resumed = state.live.hub.lock().await.resume(player, now_ms());
    dispatch(&state, resumed).await;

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
            dispatch(&state, outbound).await;
            settle_finished(&state).await;
        }
    }

    writer.abort();
    // Only the player's current socket leaving is the player leaving. A
    // replaced socket closing late must neither unregister its successor nor
    // start a disconnect grace against a player who is still here.
    if state.live.connections.remove(player, socket).await {
        let notices = state.live.hub.lock().await.disconnected(player, now_ms());
        dispatch(&state, notices).await;
    }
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
                dispatch(&state, due).await;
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
            dispatch(state, started).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn players() -> Players {
        Players {
            you: WirePlayer {
                name: "Vidit".to_owned(),
                rating: 1842,
                provisional: false,
            },
            opponent: WirePlayer {
                name: "Nihal".to_owned(),
                rating: 1907,
                provisional: true,
            },
        }
    }

    fn match_found() -> Event {
        Event::MatchFound {
            game_id: Uuid::nil(),
            your_colour: Colour::White,
            opponent: Uuid::nil(),
            time_control: "3+2".to_owned(),
            white_ms: 180_000,
            black_ms: 180_000,
            tournament: None,
        }
    }

    #[test]
    fn match_found_names_both_players_for_the_game_screen() {
        let json = serde_json::to_value(to_wire(match_found(), Some(players()))).unwrap();
        assert_eq!(
            json["you"]["name"], "Vidit",
            "the client reads your own name from `you.name`; renaming this \
             field leaves the board with an anonymous clock"
        );
        assert_eq!(
            json["opponent_profile"]["rating"], 1907,
            "the opponent's rating is read from `opponent_profile.rating`"
        );
        assert_eq!(
            json["opponent_profile"]["provisional"], true,
            "a provisional rating must say so, or the number implies a \
             precision it has not earned"
        );
    }

    #[test]
    fn the_opponent_id_survives_alongside_the_profile() {
        let json = serde_json::to_value(to_wire(match_found(), Some(players()))).unwrap();
        assert!(
            json["opponent"].is_string(),
            "blocking and reporting need the id, which a display name cannot \
             stand in for: {json}"
        );
    }

    #[test]
    fn a_failed_lookup_still_produces_a_playable_screen() {
        // Nobody should be unable to play because a display name did not load.
        let json = serde_json::to_value(to_wire(match_found(), None)).unwrap();
        assert_eq!(json["you"]["name"], "Player");
        assert_eq!(
            json["you"]["provisional"], true,
            "an unknown rating must not be presented as a settled one"
        );
    }

    #[test]
    fn resuming_reintroduces_the_players() {
        // A client resumed after being killed never saw `MatchFound`, so this
        // is the only place it can learn who it is playing.
        let resume = Event::StateResume {
            game_id: Uuid::nil(),
            fen: "8/8/8/8/8/8/8/8 w - - 0 1".to_owned(),
            history: Vec::new(),
            white_ms: 1,
            black_ms: 1,
            your_colour: Colour::Black,
            opponent: Uuid::nil(),
            time_control: "3+2".to_owned(),
        };
        let json = serde_json::to_value(to_wire(resume, Some(players()))).unwrap();
        assert_eq!(json["opponent_profile"]["name"], "Nihal");
        assert_eq!(json["you"]["rating"], 1842);
    }
}
