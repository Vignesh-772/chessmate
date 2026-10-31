//! Running the hub: routing its messages to sockets, carrying out its
//! effects, paying out finished matches and ticking its clocks.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use carrom_core::wire::{Rewards, ServerMsg};
use chrono::Utc;
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use super::CarromState;
use super::config::flag;
use super::hub::{
    CarromHub, ChargeResult, ConnId, Effect, FinishedMatch, Out, RoomClosed, Timing,
    TournamentRecord,
};
use super::progress::{self, Settled};
use super::{rooms, store, tournaments};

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
        let mut settled = settle(state, std::mem::take(&mut finished)).await;
        let mut effects = Vec::new();
        for item in out.drain(..) {
            match item {
                Out::Send { conn, user, msg } => {
                    let msg = with_settlement(state, msg, user, &mut settled).await;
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
                // Written where the hub put it, before the tournament_update
                // that follows it: a champion's app asks /me for the trophy as
                // soon as the final arrives, and a restart must find every
                // tournament a member has been shown.
                Out::Effect(Effect::RecordTournament(record)) => {
                    record_tournament(state, &record).await;
                }
                Out::Effect(effect) => effects.push(effect),
            }
        }
        // After game_over, so the client shows the result before the balance.
        let paid: BTreeSet<Uuid> = settled
            .iter()
            .filter(|(_, s)| s.win_coins.unwrap_or(0) > 0 || s.money_moved)
            .map(|(&(_, user), _)| user)
            .collect();
        for user in paid {
            notify_wallet(state, user).await;
        }
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            match effect {
                Effect::ChargeRoomCard {
                    room_id,
                    host,
                    match_id,
                } => {
                    let charged = store::charge_room_card(&state.db, host, room_id, match_id).await;
                    let result = charge_result(state, charged, host, room_id).await;
                    let mut hub = state.live.hub.lock().await;
                    out.extend(hub.room_charged(room_id, match_id, result, now_ms()));
                    finished.extend(hub.take_finished());
                }
                Effect::ChargeTournamentCard {
                    room_id,
                    host,
                    tournament_id,
                } => {
                    let charged =
                        store::charge_tournament_card(&state.db, host, room_id, tournament_id)
                            .await;
                    let result = charge_result(state, charged, host, room_id).await;
                    let mut hub = state.live.hub.lock().await;
                    out.extend(hub.tournament_charged(room_id, tournament_id, result, now_ms()));
                    finished.extend(hub.take_finished());
                }
                Effect::RecordTournament(record) => record_tournament(state, &record).await,
                Effect::TouchRoom { room_id } => touch_room(state, room_id).await,
                Effect::LeaveRoom { room_id, user } => {
                    out.extend(leave_room(state, room_id, user).await);
                }
            }
        }
    }
}

/// Writes a tournament down, trying twice more on a failure. Its last write
/// is the record a champion's trophy is counted from, and a tournament the
/// database still has running is abandoned by the next restart.
async fn record_tournament(state: &CarromState, record: &TournamentRecord) {
    let mut failure = None;
    for wait_ms in [0, 250, 1_000] {
        if wait_ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
        }
        match tournaments::record(&state.db, record).await {
            Ok(()) => return,
            Err(error) => failure = Some(error),
        }
    }
    if let Some(error) = failure {
        tracing::error!(%error, tournament = %record.id, status = ?record.status, "could not record a tournament");
    }
}

/// A room card's charge as the hub hears it, and the host's new balance
/// when one was taken.
async fn charge_result(
    state: &CarromState,
    charged: Result<store::Charge, crate::store::StoreError>,
    host: Uuid,
    room_id: Uuid,
) -> ChargeResult {
    let result = match charged {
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
    result
}

/// Takes a member out of a room as `DELETE /rooms/{id}` does, and mirrors the
/// room back into the hub. A failure is logged: the member stays in the
/// database's room, and the hub's start check still refuses them.
async fn leave_room(state: &CarromState, room_id: Uuid, user: Uuid) -> Vec<Out> {
    match store::leave_room(&state.db, room_id, user).await {
        Ok(store::Leave::Closed(room)) => {
            let mut hub = state.live.hub.lock().await;
            hub.close_room(room.id, RoomClosed::Emptied)
        }
        Ok(store::Leave::Left(room)) => {
            let Some(snapshot) = rooms::snapshot(&room) else {
                return Vec::new();
            };
            let profiles = rooms::profiles(state, &room.members).await;
            let mut hub = state.live.hub.lock().await;
            hub.sync_room(snapshot, profiles, now_ms())
        }
        Ok(store::Leave::NotMember) => Vec::new(),
        Err(error) => {
            tracing::warn!(%error, %room_id, %user, "could not take a member on another rules version out of a room");
            Vec::new()
        }
    }
}

/// What each (match, player) took from a match settled in this batch.
type Settlements = HashMap<(Uuid, Uuid), Settled>;

/// Keeps a room in use open for another `rooms.idle_minutes` from now. A
/// failure is logged: the sweep still spares the room while a game runs in it.
async fn touch_room(state: &CarromState, room_id: Uuid) {
    let until = Utc::now() + state.config.current().await.room_ttl();
    if let Err(error) = store::touch_room(&state.db, room_id, until).await {
        tracing::warn!(%error, %room_id, "could not keep a room in use open");
    }
}

/// Records finished matches and, for quick match, pays their winners and
/// settles everyone's progression: XP, counters, missions, badges and the
/// rating. A friendly is recorded and marked settled, nothing more.
///
/// A failure is logged, not retried: the players already have their result,
/// and a missing payout is a smaller problem than a result held back behind a
/// broken database.
async fn settle(state: &CarromState, finished: Vec<FinishedMatch>) -> Settlements {
    let mut settled = Settlements::new();
    if finished.is_empty() {
        return settled;
    }
    let economy = state.config.current().await.economy;
    let now = Utc::now();
    let day_start = store::day_start(now);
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
        let mut coins = HashMap::new();
        // A win handed over by a quit pays nothing, coins included, and only
        // quick match pays at all: a friendly's winners get no win coins.
        let winners: &[Uuid] = if progress::is_void(&m) || !m.kind.pays() {
            &[]
        } else {
            &m.winners
        };
        for &winner in winners {
            match store::award_win(&state.db, winner, m.match_id, &economy, day_start).await {
                Ok(paid) => {
                    coins.insert(winner, paid);
                }
                Err(error) => tracing::error!(%error, %winner, "could not pay a win"),
            }
        }
        match progress::settle_match(&state.db, &m, &coins, now).await {
            Ok(players) => {
                for (user, result) in players {
                    settled.insert((m.match_id, user), result);
                }
            }
            Err(error) => {
                tracing::error!(%error, match_id = %m.match_id, "could not settle a match's progression");
                // The win coins were paid on their own; game_over still says so.
                for (user, paid) in coins {
                    settled.insert(
                        (m.match_id, user),
                        Settled {
                            win_coins: Some(paid),
                            ..Settled::default()
                        },
                    );
                }
            }
        }
    }
    settled
}

/// Fills in a player's own copy of `game_over`: their win coins, rating
/// change and grants. An ending delivered late, to a player who was away
/// when it happened, is filled from what was recorded when it settled.
async fn with_settlement(
    state: &CarromState,
    msg: ServerMsg,
    user: Uuid,
    settled: &mut Settlements,
) -> ServerMsg {
    let ServerMsg::GameOver {
        match_id,
        winners,
        reason,
        rewards: None,
        rating: None,
        grants,
    } = msg
    else {
        return msg;
    };
    let Ok(id) = Uuid::parse_str(&match_id) else {
        return ServerMsg::GameOver {
            match_id,
            winners,
            reason,
            rewards: None,
            rating: None,
            grants,
        };
    };
    if let Entry::Vacant(slot) = settled.entry((id, user)) {
        match progress::match_result(&state.db, id, user).await {
            Ok(Some(result)) => {
                slot.insert(result);
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, %id, "could not read a settled match"),
        }
    }
    match settled.get(&(id, user)) {
        Some(result) => ServerMsg::GameOver {
            match_id,
            winners,
            reason,
            rewards: result.win_coins.map(|coins| Rewards { coins }),
            rating: result.rating.clone(),
            grants: result.grants.clone(),
        },
        None => ServerMsg::GameOver {
            match_id,
            winners,
            reason,
            rewards: None,
            rating: None,
            grants,
        },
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
    let Ok(wallet) = state.wallet(user).await else {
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
            let config = state.config.current().await;
            let (timing, open) = (config.timing(), config.flag(flag::TOURNAMENTS));
            run(&state, |hub| {
                hub.set_timing(timing);
                hub.set_tournaments_open(open);
                hub.tick(now_ms())
            })
            .await;

            tick = tick.wrapping_add(1);
            if tick.is_multiple_of(240) {
                let in_play = state.live.hub.lock().await.rooms_in_play();
                let idle_minutes = state.config.current().await.room_ttl().num_minutes();
                match store::expire_rooms(&state.db, &in_play).await {
                    Ok(expired) => {
                        let why = RoomClosed::Expired { idle_minutes };
                        for room_id in expired {
                            run(&state, |hub| hub.close_room(room_id, why)).await;
                        }
                    }
                    Err(error) => tracing::warn!(%error, "could not expire carrom rooms"),
                }
            }
        }
    });
}
