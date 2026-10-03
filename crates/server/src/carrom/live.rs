//! Running the hub: routing its messages to sockets, carrying out its
//! effects, paying out finished matches and ticking its clocks.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use carrom_core::wire::{Rewards, ServerMsg};
use chrono::Utc;
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use super::CarromState;
use super::hub::{CarromHub, ChargeResult, ConnId, Effect, FinishedMatch, Out, Timing};
use super::store;

/// What a socket's writer is asked to do.
#[derive(Debug)]
pub enum Frame {
    Text(String),
    Close(u16, &'static str),
}

/// Live sockets by connection id. Never by user: see [`ConnId`].
#[derive(Default)]
pub struct Registry(Mutex<HashMap<ConnId, mpsc::UnboundedSender<Frame>>>);

impl Registry {
    pub async fn add(&self, conn: ConnId, tx: mpsc::UnboundedSender<Frame>) {
        self.0.lock().await.insert(conn, tx);
    }

    /// Removes exactly this connection. A newer socket for the same player has
    /// a different id and is untouched.
    pub async fn remove(&self, conn: ConnId) {
        self.0.lock().await.remove(&conn);
    }

    async fn send(&self, conn: ConnId, frame: Frame) {
        if let Some(tx) = self.0.lock().await.get(&conn) {
            // A closed channel means the socket went away between the hub
            // deciding and us delivering, which is normal.
            let _ = tx.send(frame);
        }
    }
}

#[derive(Clone)]
pub struct Live {
    pub hub: Arc<Mutex<CarromHub>>,
    pub sockets: Arc<Registry>,
    next_conn: Arc<AtomicU64>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            hub: Arc::new(Mutex::new(CarromHub::new(Timing::default()))),
            sockets: Arc::new(Registry::default()),
            next_conn: Arc::new(AtomicU64::new(1)),
        }
    }
}

impl Live {
    #[must_use]
    pub fn next_conn(&self) -> ConnId {
        self.next_conn.fetch_add(1, Ordering::Relaxed)
    }

    /// Asks one socket's writer to send a close frame and stop.
    pub async fn close(&self, conn: ConnId, code: u16, reason: &'static str) {
        self.sockets.send(conn, Frame::Close(code, reason)).await;
    }
}

/// Wall-clock milliseconds, read here and passed in: the hub never reads it.
#[must_use]
pub fn now_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

/// Runs one hub operation and carries out everything it produced.
///
/// Finished matches are taken under the same lock as the operation that
/// finished them, so the `game_over` in this batch and the payout that fills
/// in its rewards always travel together.
pub async fn run(state: &CarromState, operation: impl FnOnce(&mut CarromHub) -> Vec<Out>) {
    let (out, finished) = {
        let mut hub = state.live.hub.lock().await;
        let out = operation(&mut hub);
        (out, hub.take_finished())
    };
    apply(state, out, finished).await;
}

async fn apply(state: &CarromState, mut out: Vec<Out>, mut finished: Vec<FinishedMatch>) {
    // Effects produce more output (a charged room deals its match), so this
    // loops until a batch has none left. The hub lock is never held across
    // the database call an effect makes.
    loop {
        let rewards = settle(state, std::mem::take(&mut finished)).await;
        let mut effects = Vec::new();
        for item in out.drain(..) {
            match item {
                Out::Send { conn, user, msg } => {
                    let msg = with_rewards(msg, user, &rewards);
                    if let Ok(text) = serde_json::to_string(&msg) {
                        state.live.sockets.send(conn, Frame::Text(text)).await;
                    }
                }
                Out::Close { conn, code, reason } => {
                    state
                        .live
                        .sockets
                        .send(conn, Frame::Close(code, reason))
                        .await;
                }
                Out::Effect(effect) => effects.push(effect),
            }
        }
        // After game_over, so the client shows the result before the balance.
        for (&(_, winner), _) in rewards.iter().filter(|(_, coins)| **coins > 0) {
            notify_wallet(state, winner).await;
        }
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            let Effect::ChargeRoomCard { room_id, host } = effect;
            let result = match store::charge_room_card(&state.db, host, room_id).await {
                Ok(store::Charge::Charged) => ChargeResult::Charged,
                Ok(store::Charge::AlreadyCharged) => ChargeResult::AlreadyCharged,
                Ok(store::Charge::NoCards) => ChargeResult::NoCards,
                Err(error) => {
                    tracing::error!(%error, %room_id, "could not charge a room card");
                    ChargeResult::Failed
                }
            };
            if result == ChargeResult::Charged {
                notify_wallet(state, host).await;
            }
            let mut hub = state.live.hub.lock().await;
            out.extend(hub.room_charged(room_id, result, now_ms()));
            finished.extend(hub.take_finished());
        }
    }
}

/// Coins paid per (match, winner) in this batch.
type Payouts = HashMap<(Uuid, Uuid), i64>;

/// Records finished matches and pays their winners.
///
/// A failure is logged, not retried: the players already have their result,
/// and a missing payout is a smaller problem than a result held back behind a
/// broken database.
async fn settle(state: &CarromState, finished: Vec<FinishedMatch>) -> Payouts {
    let mut paid = Payouts::new();
    if finished.is_empty() {
        return paid;
    }
    let economy = state.config.current().await.economy;
    let day_start = store::day_start(Utc::now());
    for m in finished {
        let started_at = chrono::DateTime::from_timestamp_millis(m.started_at_ms as i64)
            .unwrap_or_else(Utc::now);
        let record = store::MatchRecord {
            id: m.match_id,
            mode: mode_name(m.mode),
            players: &m.players,
            winners: &m.winners,
            reason: reason_name(m.reason),
            room_id: m.room_id,
            shots: i32::try_from(m.shots).unwrap_or(i32::MAX),
            final_hash: &m.final_hash,
            started_at,
        };
        if let Err(error) = store::record_match(&state.db, &record).await {
            tracing::error!(%error, match_id = %m.match_id, "could not record a match");
        }
        for &winner in &m.winners {
            match store::award_win(&state.db, winner, m.match_id, &economy, day_start).await {
                Ok(coins) => {
                    paid.insert((m.match_id, winner), coins);
                }
                Err(error) => tracing::error!(%error, %winner, "could not pay a win"),
            }
        }
    }
    paid
}

/// Fills in a winner's `rewards` on their own copy of `game_over`.
fn with_rewards(msg: ServerMsg, user: Uuid, paid: &Payouts) -> ServerMsg {
    match msg {
        ServerMsg::GameOver {
            match_id,
            winners,
            reason,
            rewards: None,
            rating,
            grants,
        } => {
            let coins = Uuid::parse_str(&match_id)
                .ok()
                .and_then(|id| paid.get(&(id, user)).copied());
            ServerMsg::GameOver {
                match_id,
                winners,
                reason,
                rewards: coins.map(|coins| Rewards { coins }),
                rating,
                grants,
            }
        }
        other => other,
    }
}

fn mode_name(mode: carrom_core::Mode) -> &'static str {
    match mode {
        carrom_core::Mode::Freestyle => "freestyle",
        carrom_core::Mode::Classic => "classic",
        carrom_core::Mode::DiscPool => "disc_pool",
    }
}

fn reason_name(reason: carrom_core::wire::EndReason) -> &'static str {
    use carrom_core::wire::EndReason;
    match reason {
        EndReason::Finished => "finished",
        EndReason::Resigned => "resigned",
        EndReason::Abandoned => "abandoned",
        EndReason::TimedOut => "timed_out",
    }
}

/// Sends a player their balance, if they have a socket open. Called after
/// anything outside a request of theirs moved it: a win, a room card, an ad
/// reward arriving from AdMob.
pub async fn notify_wallet(state: &CarromState, user: Uuid) {
    let Some(conn) = state.live.hub.lock().await.conn_of(user) else {
        return;
    };
    let Ok(wallet) = store::wallet(&state.db, user).await else {
        return;
    };
    let msg = ServerMsg::WalletUpdate {
        coins: wallet.coins,
        room_cards: wallet.room_cards,
    };
    if let Ok(text) = serde_json::to_string(&msg) {
        state.live.sockets.send(conn, Frame::Text(text)).await;
    }
}

/// Drives the hub's clocks. Nothing in a request path can: a turn running out
/// is precisely the case where no message arrives.
pub fn spawn_caretaker(state: CarromState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_millis(250));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut tick: u64 = 0;
        loop {
            ticker.tick().await;
            let turn_ms = state.config.current().await.turn_ms();
            run(&state, |hub| {
                hub.set_turn_ms(turn_ms);
                hub.tick(now_ms())
            })
            .await;

            tick = tick.wrapping_add(1);
            if tick.is_multiple_of(240) {
                match store::expire_rooms(&state.db).await {
                    Ok(expired) => {
                        for room_id in expired {
                            run(&state, |hub| hub.close_room(room_id)).await;
                        }
                    }
                    Err(error) => tracing::warn!(%error, "could not expire carrom rooms"),
                }
            }
        }
    });
}
