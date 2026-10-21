//! The carrom live-game hub: connections, quick-match queues, room lobbies and
//! running matches.
//!
//! Pure, like chess's hub: events and `now_ms` in, messages out. It never
//! reads a clock, touches a socket or waits on a database, which is what lets
//! every rule below be tested by name with time as a plain number. Things only
//! the database can decide (charging a room card) leave as an [`Out::Effect`]
//! and come back as an event.
//!
//! Turn numbers on the wire are `GameState::shot_number`: the number of the
//! shot the client is aiming. A `shoot` names the number it was aimed at, so a
//! retry after a dropped connection is recognisably the same shot.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use carrom_core::layout::{Kind, kind};
use carrom_core::rules::Queen;
use carrom_core::wire::{
    ClientMsg, EndReason, PlayerView, RoomScore, SeatView, ServerMsg, close_code,
};
use carrom_core::{GameConfig, GameState, Mode, ShotOutcome, Status, apply_shot, state_hash};
use uuid::Uuid;

/// One WebSocket connection. Connections are keyed by this, never by user:
/// a user reconnecting has two for a moment, and tearing down the old one
/// must not remove the new one (chess's gateway gets this wrong).
pub type ConnId = u64;

/// How a player is shown to the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub public_id: String,
    pub name: String,
    pub striker_skin: Option<String>,
}

/// A live match, as the admin dashboard lists it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LiveMatch {
    pub match_id: Uuid,
    pub room_code: Option<String>,
    pub mode: String,
    pub players: Vec<LivePlayer>,
    pub shots: u32,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LivePlayer {
    pub user: Uuid,
    pub name: String,
    pub score: i32,
    pub connected: bool,
    pub out: bool,
}

/// The clock rules. Defaults are the documented ones and equal the config's
/// defaults; tests shrink nothing, they just move `now`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub turn_ms: u64,
    pub grace_ms: u64,
    pub bot_offer_ms: u64,
    pub max_timeouts: u8,
    pub aims_per_second: u32,
    /// Most of a shot's simulated duration credited to the next turn, so the
    /// time a client spends animating a shot does not come out of the next
    /// player's clock. Capped so a pathological shot cannot stall a game.
    pub animation_cap_ms: u64,
    /// The 3-2-1 the app plays before a match's first turn (owner, 6 October
    /// 2026), added to that turn's clock so the countdown is not taken out of
    /// it. The app's countdown is the same length (`MatchController`).
    pub start_countdown_ms: u64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            turn_ms: 20_000,
            grace_ms: 60_000,
            bot_offer_ms: 30_000,
            max_timeouts: 3,
            aims_per_second: 10,
            animation_cap_ms: 10_000,
            start_countdown_ms: 3_000,
        }
    }
}

/// Something only the caller can do, whose result comes back as an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Take one room card from the host for the room's match `match_id`,
    /// then call [`CarromHub::room_charged`]. The ledger key is the match's
    /// (`room:{room}:match:{match}`), which no restart can replay.
    ChargeRoomCard {
        room_id: Uuid,
        host: Uuid,
        match_id: Uuid,
    },
    /// Push the room's expiry a full `rooms.idle_minutes` past now: one of
    /// its games started or ended, so it is in use. Nothing comes back.
    TouchRoom { room_id: Uuid },
}

/// Why a room's lobby went away, which is what its members are told. The
/// code is `room_closed` whatever the reason, so every app leaves the lobby.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomClosed {
    /// The last member left.
    Emptied,
    /// Closed from the admin dashboard.
    ByAdmin,
    /// No game started or ended in it for `idle_minutes`.
    Expired { idle_minutes: i64 },
}

impl RoomClosed {
    fn message(self) -> String {
        match self {
            Self::Emptied => "everyone left this room".to_owned(),
            Self::ByAdmin => "a moderator closed this room".to_owned(),
            Self::Expired { idle_minutes } => {
                format!("this room expired after {idle_minutes} minutes without a game")
            }
        }
    }
}

// `Send` carries a whole `GameState` and the others are tiny. Boxing it would
// add an allocation per message to save stack space in a Vec that is drained
// straight into a channel, so the size difference is accepted.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Send {
        conn: ConnId,
        user: Uuid,
        msg: ServerMsg,
    },
    Close {
        conn: ConnId,
        code: u16,
        reason: &'static str,
    },
    Effect(Effect),
}

/// What the database said about a room-card charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeResult {
    Charged,
    AlreadyCharged,
    NoCards,
    Failed,
}

/// What one seat did in a match, counted from the server's own shot
/// results: the facts its XP, counters and missions are paid on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SeatStats {
    /// Strikes this seat took. Skipped turns are not strikes.
    pub shots: u32,
    /// Coins of its own that a clean strike of its kept: any coin in
    /// Freestyle, its colour in Classic and Disc Pool.
    pub own_pieces: u32,
    /// Queens this seat's strike covered.
    pub queens: u32,
    /// Strikes that kept two or more of its own coins.
    pub multi_pots: u32,
    /// Strikes that sank the striker.
    pub fouls: u32,
    /// The seat left before the end: it resigned, was abandoned or timed
    /// out. A seat still at the table when the game ended did not, however
    /// few strikes it took.
    pub left: bool,
}

impl SeatStats {
    /// Counts one strike by the seat that took it. `queen_before` is the
    /// queen as it stood before the strike.
    fn count(&mut self, state: &GameState, queen_before: Queen, outcome: &ShotOutcome) {
        self.shots += 1;
        if outcome.foul {
            self.fouls += 1;
            return;
        }
        let shooter = outcome.shooter;
        let own = |id: usize| match state.config.mode {
            Mode::Freestyle => matches!(kind(id), Kind::White | Kind::Black),
            Mode::Classic | Mode::DiscPool => {
                kind(id)
                    == if state.team_of(shooter) == 0 {
                        Kind::White
                    } else {
                        Kind::Black
                    }
            }
        };
        // A coin the rules put straight back (a due paid, a colour finished
        // before the queen) was not kept.
        let kept = outcome
            .pocketed
            .iter()
            .filter(|&&id| own(usize::from(id)) && !outcome.returned.contains(&id))
            .count() as u32;
        self.own_pieces += kept;
        if kept >= 2 {
            self.multi_pots += 1;
        }
        if !matches!(queen_before, Queen::Covered(_)) && matches!(state.queen, Queen::Covered(_)) {
            self.queens += 1;
        }
    }
}

/// What a match is played as, which decides what it pays (owner, 21 October
/// 2026). Carried explicitly, never read off `room_id`: a tournament is
/// played in a room too, and settles like a friendly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    /// Quick match: rated, and paid in win coins, XP and progress.
    Quick,
    /// A friendly room's match. The room keeps its scoreboard; nothing else
    /// moves, so two phones in one room cannot farm XP or coins.
    Friendly,
    /// A tournament room's match (not built yet). Settles like a friendly.
    Tournament,
}

impl MatchKind {
    /// Whether the match pays and counts: win coins, XP and levels, the
    /// counters, missions, badges, the first-win bonus, the streak and the
    /// rating. Only quick match does.
    #[must_use]
    pub const fn pays(self) -> bool {
        matches!(self, Self::Quick)
    }
}

/// A match that has ended, for the caller to record and pay out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedMatch {
    pub match_id: Uuid,
    pub mode: Mode,
    /// Seat order.
    pub players: Vec<Uuid>,
    pub winners: Vec<Uuid>,
    pub reason: EndReason,
    pub kind: MatchKind,
    pub room_id: Option<Uuid>,
    pub shots: u32,
    pub final_hash: String,
    pub started_at_ms: u64,
    /// Who each seat played for: its own seat in Freestyle, its team in
    /// Classic and Disc Pool. Seats on one side are partners, not opponents.
    pub sides: Vec<u8>,
    /// Seat order.
    pub stats: Vec<SeatStats>,
}

/// A room as the database holds it; the hub mirrors it for the lobby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSnapshot {
    pub id: Uuid,
    pub code: String,
    pub host: Uuid,
    pub seats: u8,
    pub mode: Mode,
    /// Seat order; the host is first.
    pub members: Vec<Uuid>,
}

struct Presence {
    conn: ConnId,
    aim_window_start: u64,
    aims_in_window: u32,
}

struct Queued {
    user: Uuid,
    since_ms: u64,
    offered_bot: bool,
}

struct Seat {
    user: Uuid,
    /// Forfeited: resigned, timed out three times, or gone past the grace.
    out: bool,
    consecutive_timeouts: u8,
    disconnected_at: Option<u64>,
}

struct Match {
    kind: MatchKind,
    room: Option<(Uuid, String)>,
    seats: Vec<Seat>,
    state: GameState,
    deadline_ms: u64,
    started_at_ms: u64,
    /// Every `shot_result` sent, by turn number. A duplicate `shoot` is
    /// answered from here rather than simulated again.
    played: HashMap<u32, ServerMsg>,
    /// Seat order.
    stats: Vec<SeatStats>,
}

struct Lobby {
    snapshot: RoomSnapshot,
    /// The id the room's next match will have. Every match costs the host one
    /// room card (the owner's rule of 3 October 2026), charged under this id,
    /// and it is kept until a match starts with it: a start refused after its
    /// card was charged, then retried, never pays twice. It is minted, not
    /// counted, because a count kept here restarts at 0 with the hub, and the
    /// next game's key would then be one already paid.
    pending_match: Option<Uuid>,
    /// Each player's (wins, games) across this room's matches: the room scoreboard.
    scores: BTreeMap<Uuid, (u32, u32)>,
    starting: bool,
    match_id: Option<Uuid>,
}

#[derive(Default)]
pub struct CarromHub {
    timing: Timing,
    online: HashMap<Uuid, Presence>,
    profiles: HashMap<Uuid, Profile>,
    queues: HashMap<(u8, u8), Vec<Queued>>,
    matches: HashMap<Uuid, Match>,
    playing: HashMap<Uuid, Uuid>,
    lobbies: HashMap<Uuid, Lobby>,
    in_lobby: HashMap<Uuid, Uuid>,
    finished: Vec<FinishedMatch>,
    /// Endings that happened while a player was away, delivered if they come
    /// back within the disconnect grace. The deadline is stamped by the next
    /// tick (`None` until then), because `finish` is not given the time.
    missed_endings: HashMap<Uuid, (Option<u64>, ServerMsg)>,
}

fn mode_key(mode: Mode) -> u8 {
    match mode {
        Mode::Freestyle => 0,
        Mode::Classic => 1,
        Mode::DiscPool => 2,
    }
}

/// Why a game cannot be dealt: an `error` to send, kept small because it
/// travels in a `Result`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Refusal {
    code: &'static str,
    message: &'static str,
}

impl Refusal {
    fn msg(self) -> ServerMsg {
        error(self.code, self.message)
    }
}

/// Whether carrom-core deals a game of `mode` for `players`, and the count as
/// it takes it. The one place the hub states it, so a room start and the queue
/// refuse exactly what dealing would.
fn playable(mode: Mode, players: usize) -> Result<u8, Refusal> {
    // Mode does not matter yet: carrom-core plays 2 or 4 in every mode.
    let _ = mode;
    match u8::try_from(players) {
        Ok(count @ (2 | 4)) => Ok(count),
        _ => Err(Refusal {
            code: "bad_players",
            message: "carrom is played by 2 or 4",
        }),
    }
}

fn error(code: &str, message: &str) -> ServerMsg {
    ServerMsg::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

impl CarromHub {
    #[must_use]
    pub fn new(timing: Timing) -> Self {
        Self {
            timing,
            ..Self::default()
        }
    }

    /// Follows the served config: `turn_seconds`, the disconnect grace, the
    /// bot offer and timeouts to forfeit. The caller clamps them
    /// (`CarromConfig::timing`). A turn already running keeps the clock it was
    /// promised; a grace or a wait already running is measured against the new
    /// value at the next tick.
    pub fn set_timing(&mut self, timing: Timing) {
        self.timing = timing;
    }

    #[must_use]
    pub fn is_playing(&self, user: Uuid) -> bool {
        self.playing.contains_key(&user)
    }

    #[must_use]
    pub fn conn_of(&self, user: Uuid) -> Option<ConnId> {
        self.online.get(&user).map(|p| p.conn)
    }

    /// Every room with a game running now, which the expiry sweep must
    /// leave open however old they are.
    #[must_use]
    pub fn rooms_in_play(&self) -> Vec<Uuid> {
        self.lobbies
            .iter()
            .filter(|(_, l)| l.match_id.is_some())
            .map(|(&id, _)| id)
            .collect()
    }

    /// Whether this room has a game running right now.
    #[must_use]
    pub fn room_in_play(&self, room_id: Uuid) -> bool {
        self.lobbies
            .get(&room_id)
            .is_some_and(|l| l.match_id.is_some())
    }

    /// Matches that have ended since the last call. Draining, so each is
    /// recorded and paid exactly once.
    pub fn take_finished(&mut self) -> Vec<FinishedMatch> {
        std::mem::take(&mut self.finished)
    }

    // ---- connections ----------------------------------------------------

    /// A socket has been authenticated as `user`.
    pub fn connect(&mut self, user: Uuid, conn: ConnId, profile: Profile, now: u64) -> Vec<Out> {
        let mut out = Vec::new();
        self.profiles.insert(user, profile);
        let previous = self.online.insert(
            user,
            Presence {
                conn,
                aim_window_start: now,
                aims_in_window: 0,
            },
        );
        // One live socket per account. The newest wins: it is the device the
        // player is holding, and the old one is most likely a dead connection
        // the phone has not noticed yet.
        if let Some(previous) = previous
            && previous.conn != conn
        {
            out.push(Out::Close {
                conn: previous.conn,
                code: close_code::REPLACED,
                reason: "replaced",
            });
        }

        if let Some(&match_id) = self.playing.get(&user) {
            // state_resume first: the reconnecting client must be able to draw
            // the board before any message that assumes it has one.
            out.extend(self.resume(match_id, user, now));
            let m = self
                .matches
                .get_mut(&match_id)
                .expect("playing points at a live match");
            if let Some(seat) = m.seats.iter().position(|s| s.user == user) {
                let was_away = m.seats[seat].disconnected_at.take().is_some();
                if was_away && !m.seats[seat].out {
                    let msg = ServerMsg::PlayerReconnected { player: seat as u8 };
                    out.extend(self.broadcast(match_id, Some(user), &msg));
                }
            }
        } else if let Some(&room_id) = self.in_lobby.get(&user) {
            out.extend(self.room_update(room_id));
        }
        // A player who dropped just as the game ended would otherwise wait for a
        // state_resume that never comes and never learn who won.
        if let Some((_, ending)) = self.missed_endings.remove(&user)
            && !self.playing.contains_key(&user)
        {
            out.extend(self.to_opt(user, ending));
        }
        out
    }

    /// A socket has closed.
    ///
    /// Ignored unless `conn` is the user's current connection: a socket that
    /// was replaced closes *after* its replacement connected, and treating
    /// that as the player leaving would start a disconnect grace against a
    /// player who is sitting right there.
    pub fn disconnect(&mut self, user: Uuid, conn: ConnId, now: u64) -> Vec<Out> {
        if self.online.get(&user).map(|p| p.conn) != Some(conn) {
            return Vec::new();
        }
        self.online.remove(&user);
        self.leave_queues(user);
        let mut out = Vec::new();

        if let Some(&match_id) = self.playing.get(&user) {
            let grace_seconds = (self.timing.grace_ms / 1000) as u32;
            let m = self
                .matches
                .get_mut(&match_id)
                .expect("playing points at a live match");
            if let Some(seat) = m.seats.iter().position(|s| s.user == user)
                && !m.seats[seat].out
            {
                m.seats[seat].disconnected_at = Some(now);
                let msg = ServerMsg::PlayerDisconnected {
                    player: seat as u8,
                    grace_seconds,
                };
                out.extend(self.broadcast(match_id, Some(user), &msg));
            }
        } else if let Some(&room_id) = self.in_lobby.get(&user) {
            out.extend(self.room_update(room_id));
        } else if !self.seated_anywhere(user) {
            // Kept while any match still shows this player, including one they
            // forfeited that the others are finishing.
            self.profiles.remove(&user);
        }
        out
    }

    fn seated_anywhere(&self, user: Uuid) -> bool {
        self.matches
            .values()
            .any(|m| m.seats.iter().any(|s| s.user == user))
    }

    /// A message from a client.
    pub fn handle(&mut self, user: Uuid, conn: ConnId, msg: ClientMsg, now: u64) -> Vec<Out> {
        // A replaced socket can still deliver a message or two before it
        // closes. It no longer speaks for the player.
        if self.conn_of(user) != Some(conn) {
            return Vec::new();
        }
        match msg {
            ClientMsg::Ping => vec![self.to(user, ServerMsg::Pong)],
            ClientMsg::QueueJoin { mode, players } => self.queue_join(user, mode, players, now),
            ClientMsg::QueueLeave => {
                self.leave_queues(user);
                Vec::new()
            }
            ClientMsg::RoomStart { room_id } => self.room_start(user, &room_id),
            ClientMsg::Aim {
                turn,
                place,
                dir_x,
                dir_y,
                power,
            } => self.aim(user, turn, place, dir_x, dir_y, power, now),
            ClientMsg::Shoot { turn, shot } => self.shoot(user, turn, shot, now),
            ClientMsg::Emote { id } => self.emote(user, id),
            ClientMsg::Resign => self.resign(user, now),
            ClientMsg::StateRequest => {
                if let Some(&match_id) = self.playing.get(&user) {
                    self.resume(match_id, user, now)
                } else if let Some(&room_id) = self.in_lobby.get(&user) {
                    self.room_update(room_id)
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// The timed duties: turn clocks, disconnect graces and bot offers. None of
    /// these can be triggered by a message, because each is about a message
    /// that did not arrive.
    pub fn tick(&mut self, now: u64) -> Vec<Out> {
        let mut out = Vec::new();

        let grace = self.timing.grace_ms;
        self.missed_endings
            .retain(|_, (deadline, _)| match deadline {
                None => {
                    *deadline = Some(now + grace);
                    true
                }
                Some(at) => now < *at,
            });

        let mut offers = Vec::new();
        for queue in self.queues.values_mut() {
            for queued in queue.iter_mut() {
                if !queued.offered_bot
                    && now.saturating_sub(queued.since_ms) >= self.timing.bot_offer_ms
                {
                    queued.offered_bot = true;
                    offers.push(queued.user);
                }
            }
        }
        for user in offers {
            out.extend(self.to_opt(user, ServerMsg::OfferBotGame));
        }

        let mut ids: Vec<Uuid> = self.matches.keys().copied().collect();
        ids.sort_unstable();
        for match_id in ids {
            let grace = self.timing.grace_ms;
            let gone: Vec<u8> = self.matches[&match_id]
                .seats
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    !s.out
                        && s.disconnected_at
                            .is_some_and(|t| now.saturating_sub(t) >= grace)
                })
                .map(|(i, _)| i as u8)
                .collect();
            for seat in gone {
                if self.matches.contains_key(&match_id) {
                    out.extend(self.forfeit(match_id, seat, EndReason::Abandoned, now));
                }
            }
            if let Some(m) = self.matches.get(&match_id)
                && now >= m.deadline_ms
            {
                out.extend(self.time_out(match_id, now));
            }
        }
        out
    }

    // ---- rooms ------------------------------------------------------------

    /// Mirrors a room's membership from the database, and tells everybody in
    /// it. Called after every REST change to a room.
    pub fn sync_room(
        &mut self,
        snapshot: RoomSnapshot,
        profiles: Vec<(Uuid, Profile)>,
    ) -> Vec<Out> {
        for (user, profile) in profiles {
            self.profiles.entry(user).or_insert(profile);
        }
        let room_id = snapshot.id;
        let before: Vec<Uuid> = self
            .lobbies
            .get(&room_id)
            .map(|l| l.snapshot.members.clone())
            .unwrap_or_default();
        for user in before {
            if !snapshot.members.contains(&user) && self.in_lobby.get(&user) == Some(&room_id) {
                self.in_lobby.remove(&user);
            }
        }
        for &user in &snapshot.members {
            // One lobby at a time: joining this one leaves any other.
            if let Some(old) = self.in_lobby.insert(user, room_id)
                && old != room_id
                && let Some(lobby) = self.lobbies.get_mut(&old)
            {
                lobby.snapshot.members.retain(|&m| m != user);
            }
        }
        match self.lobbies.get_mut(&room_id) {
            Some(lobby) => lobby.snapshot = snapshot,
            None => {
                self.lobbies.insert(
                    room_id,
                    Lobby {
                        snapshot,
                        pending_match: None,
                        scores: BTreeMap::new(),
                        starting: false,
                        match_id: None,
                    },
                );
            }
        }
        self.room_update(room_id)
    }

    /// The room is gone. Members still in the lobby are told why; a game
    /// already running from it plays on.
    pub fn close_room(&mut self, room_id: Uuid, why: RoomClosed) -> Vec<Out> {
        let Some(lobby) = self.lobbies.remove(&room_id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for user in lobby.snapshot.members {
            if self.in_lobby.get(&user) == Some(&room_id) {
                self.in_lobby.remove(&user);
                out.extend(self.to_opt(user, error("room_closed", &why.message())));
            }
        }
        out
    }

    fn room_start(&mut self, user: Uuid, room_id: &str) -> Vec<Out> {
        let Ok(room_id) = Uuid::parse_str(room_id) else {
            return vec![self.to(user, error("no_such_room", "that room does not exist"))];
        };
        let Some(lobby) = self.lobbies.get(&room_id) else {
            return vec![self.to(user, error("no_such_room", "that room does not exist"))];
        };
        if lobby.snapshot.host != user {
            return vec![self.to(user, error("not_host", "only the host can start the game"))];
        }
        if let Some(refusal) = self.why_not_start(room_id) {
            return vec![self.to(user, refusal)];
        }
        let lobby = self.lobbies.get_mut(&room_id).expect("checked above");
        lobby.starting = true;
        let match_id = *lobby.pending_match.get_or_insert_with(Uuid::new_v4);
        vec![Out::Effect(Effect::ChargeRoomCard {
            room_id,
            host: user,
            match_id,
        })]
    }

    /// Everything that could stop a room's game from starting, so that the
    /// host is told why *before* a card is charged, never after. Checked
    /// again once the card is charged, because the lobby may have changed
    /// meanwhile.
    fn why_not_start(&self, room_id: Uuid) -> Option<ServerMsg> {
        let lobby = self.lobbies.get(&room_id)?;
        if lobby.match_id.is_some() || lobby.starting {
            return Some(error(
                "already_playing",
                "this room's game has already started",
            ));
        }
        let members = &lobby.snapshot.members;
        if members.len() != usize::from(lobby.snapshot.seats) {
            return Some(error(
                "room_not_full",
                "every seat must be filled before the game starts",
            ));
        }
        if let Err(refusal) = playable(lobby.snapshot.mode, members.len()) {
            return Some(refusal.msg());
        }
        if members.iter().any(|m| self.playing.contains_key(m)) {
            return Some(error(
                "already_playing",
                "someone in this room is still in another game",
            ));
        }
        None
    }

    /// The database's answer to [`Effect::ChargeRoomCard`] for `match_id`.
    pub fn room_charged(
        &mut self,
        room_id: Uuid,
        match_id: Uuid,
        result: ChargeResult,
        now: u64,
    ) -> Vec<Out> {
        let Some(lobby) = self.lobbies.get_mut(&room_id) else {
            return Vec::new();
        };
        // An answer for a start this lobby never asked for: the room was
        // closed and opened again while the charge was out. Its host did not
        // press start, so nothing starts.
        if lobby.pending_match != Some(match_id) {
            return Vec::new();
        }
        lobby.starting = false;
        let host = lobby.snapshot.host;
        match result {
            ChargeResult::Charged | ChargeResult::AlreadyCharged => {
                if let Some(refusal) = self.why_not_start(room_id) {
                    return self.to_opt(host, refusal).into_iter().collect();
                }
                self.start_room_match(room_id, match_id, now)
            }
            ChargeResult::NoCards => self
                .to_opt(
                    host,
                    error("no_room_cards", "every match uses one room card"),
                )
                .into_iter()
                .collect(),
            ChargeResult::Failed => self
                .to_opt(
                    host,
                    error("internal", "could not start the room; try again"),
                )
                .into_iter()
                .collect(),
        }
    }

    fn start_room_match(&mut self, room_id: Uuid, match_id: Uuid, now: u64) -> Vec<Out> {
        let lobby = &self.lobbies[&room_id];
        let players = lobby.snapshot.members.clone();
        let mode = lobby.snapshot.mode;
        let code = lobby.snapshot.code.clone();
        let host = lobby.snapshot.host;
        // Every room is a friendly until tournament rooms exist.
        match self.start_match(
            match_id,
            players,
            mode,
            MatchKind::Friendly,
            Some((room_id, code)),
            now,
        ) {
            Ok(mut out) => {
                if let Some(lobby) = self.lobbies.get_mut(&room_id) {
                    lobby.match_id = Some(match_id);
                    lobby.pending_match = None;
                }
                out.push(Out::Effect(Effect::TouchRoom { room_id }));
                out
            }
            // why_not_start asks everything start_match does, so this is a
            // bug if it happens; the host still hears why, and the card
            // stays with the pending match for the retry.
            Err(refusal) => self.to_opt(host, refusal.msg()).into_iter().collect(),
        }
    }

    fn room_update(&self, room_id: Uuid) -> Vec<Out> {
        let Some(lobby) = self.lobbies.get(&room_id) else {
            return Vec::new();
        };
        let snap = &lobby.snapshot;
        let seats = (0..snap.seats)
            .map(|seat| {
                let user = snap.members.get(usize::from(seat)).copied();
                SeatView {
                    seat,
                    player: user.map(|u| self.player_view(seat, u)),
                    // Ready means present: a host deciding whether to start
                    // needs to know who would be dropped into a grace timer.
                    ready: user.is_some_and(|u| self.online.contains_key(&u)),
                }
            })
            .collect();
        let scoreboard = snap
            .members
            .iter()
            .enumerate()
            .filter_map(|(seat, &user)| {
                let &(wins, games) = lobby.scores.get(&user)?;
                let view = self.player_view(seat as u8, user);
                Some(RoomScore {
                    public_id: view.public_id,
                    name: view.name,
                    wins,
                    games,
                })
            })
            .collect();
        let msg = ServerMsg::RoomUpdate {
            room_id: room_id.to_string(),
            code: snap.code.clone(),
            host: snap
                .members
                .iter()
                .position(|&m| m == snap.host)
                .unwrap_or(0) as u8,
            seats,
            scoreboard,
        };
        snap.members
            .iter()
            .filter_map(|&user| self.to_opt(user, msg.clone()))
            .collect()
    }

    // ---- queue ------------------------------------------------------------

    fn queue_join(&mut self, user: Uuid, mode: Mode, players: u8, now: u64) -> Vec<Out> {
        if let Err(refusal) = playable(mode, usize::from(players)) {
            return vec![self.to(user, refusal.msg())];
        }
        if self.playing.contains_key(&user) {
            return vec![self.to(
                user,
                error("already_playing", "finish or resign your game first"),
            )];
        }
        let key = (mode_key(mode), players);
        if self
            .queues
            .get(&key)
            .is_some_and(|q| q.iter().any(|e| e.user == user))
        {
            return Vec::new();
        }
        self.leave_queues(user);
        let queue = self.queues.entry(key).or_default();
        queue.push(Queued {
            user,
            since_ms: now,
            offered_bot: false,
        });
        if queue.len() < usize::from(players) {
            return Vec::new();
        }
        // First come, first seated: whoever waited longest shoots first.
        let seated: Vec<Uuid> = queue
            .drain(..usize::from(players))
            .map(|q| q.user)
            .collect();
        let started = self.start_match(Uuid::new_v4(), seated, mode, MatchKind::Quick, None, now);
        started.unwrap_or_else(|refusal| vec![self.to(user, refusal.msg())])
    }

    fn leave_queues(&mut self, user: Uuid) {
        for queue in self.queues.values_mut() {
            queue.retain(|q| q.user != user);
        }
    }

    // ---- matches ----------------------------------------------------------

    /// Deals a match. Every refusal here is one [`playable`] states, which
    /// the room's start and the queue ask first.
    fn start_match(
        &mut self,
        id: Uuid,
        players: Vec<Uuid>,
        mode: Mode,
        kind: MatchKind,
        room: Option<(Uuid, String)>,
        now: u64,
    ) -> Result<Vec<Out>, Refusal> {
        // carrom-core asserts its player count. Refuse rather than panic the
        // hub, which every game on the server shares.
        let count = playable(mode, players.len())?;
        for &user in &players {
            self.leave_queues(user);
            self.playing.insert(user, id);
        }
        let state = GameState::new(GameConfig::new(mode, count));
        let room_code = room.as_ref().map(|(_, code)| code.clone());
        self.matches.insert(
            id,
            Match {
                kind,
                room,
                seats: players
                    .iter()
                    .map(|&user| Seat {
                        user,
                        out: false,
                        consecutive_timeouts: 0,
                        disconnected_at: None,
                    })
                    .collect(),
                state: state.clone(),
                deadline_ms: now + self.timing.start_countdown_ms + self.timing.turn_ms,
                started_at_ms: now,
                played: HashMap::new(),
                stats: vec![SeatStats::default(); players.len()],
            },
        );

        let views = self.player_views(id);
        let mut out = Vec::new();
        for (seat, &user) in players.iter().enumerate() {
            out.extend(self.to_opt(
                user,
                ServerMsg::MatchFound {
                    match_id: id.to_string(),
                    you: seat as u8,
                    players: views.clone(),
                    state: state.clone(),
                    turn_seconds: self.turn_seconds(),
                    room_code: room_code.clone(),
                },
            ));
        }
        out.extend(self.announce_turn(id, now));
        Ok(out)
    }

    fn turn_seconds(&self) -> u32 {
        (self.timing.turn_ms / 1000) as u32
    }

    fn seat_of(&self, match_id: Uuid, user: Uuid) -> Option<u8> {
        self.matches
            .get(&match_id)?
            .seats
            .iter()
            .position(|s| s.user == user)
            .map(|i| i as u8)
    }

    fn shoot(&mut self, user: Uuid, turn: u32, shot: carrom_core::ShotInput, now: u64) -> Vec<Out> {
        let Some(&match_id) = self.playing.get(&user) else {
            return vec![self.to(user, error("not_playing", "you are not in a game"))];
        };
        let seat = self
            .seat_of(match_id, user)
            .expect("a player is seated in their match");
        let m = self
            .matches
            .get_mut(&match_id)
            .expect("playing points at a live match");
        let reject = |reason: &str| ServerMsg::ShotRejected {
            turn,
            reason: reason.to_owned(),
        };

        if turn < m.state.shot_number {
            // A retry of a shot already played is answered, not replayed: the
            // client lost the result, not the shot.
            let answer = match m.played.get(&turn) {
                Some(result @ ServerMsg::ShotResult { player, .. }) if *player == seat => {
                    result.clone()
                }
                _ => reject("turn_over"),
            };
            return vec![self.to(user, answer)];
        }
        if turn > m.state.shot_number {
            return vec![self.to(user, reject("not_yet"))];
        }
        if m.seats[usize::from(seat)].out {
            return vec![self.to(user, reject("forfeited"))];
        }
        if m.state.turn != seat {
            return vec![self.to(user, reject("not_your_turn"))];
        }

        let queen_before = m.state.queen;
        let outcome = match apply_shot(&mut m.state, &shot, |_, _| {}) {
            Ok(outcome) => outcome,
            // The rules refused it before simulating, so the state is
            // untouched and the turn clock keeps running.
            Err(e) => return vec![self.to(user, reject(e.code()))],
        };
        m.stats[usize::from(seat)].count(&m.state, queen_before, &outcome);
        m.seats[usize::from(seat)].consecutive_timeouts = 0;
        let steps = u64::from(outcome.steps);
        let result = ServerMsg::ShotResult {
            turn,
            player: seat,
            shot,
            outcome,
            hash: state_hash(&m.state),
            state: m.state.clone(),
        };
        m.played.insert(turn, result.clone());
        let over = m.state.status != Status::Playing;

        let mut out = self.broadcast(match_id, None, &result);
        if over {
            out.extend(self.finish_by_rules(match_id));
        } else {
            let allowance = steps.min(self.timing.animation_cap_ms);
            out.extend(self.advance(match_id, now, allowance));
        }
        out
    }

    /// The player to move ran out of time.
    fn time_out(&mut self, match_id: Uuid, now: u64) -> Vec<Out> {
        let max = self.timing.max_timeouts;
        let m = self
            .matches
            .get_mut(&match_id)
            .expect("timing out a live match");
        let seat = m.state.turn;
        let turn = m.state.shot_number;
        m.state.skip_turn();
        let timeouts = {
            let s = &mut m.seats[usize::from(seat)];
            s.consecutive_timeouts += 1;
            s.consecutive_timeouts
        };
        let skipped = ServerMsg::TurnSkipped {
            turn,
            player: seat,
            hash: state_hash(&m.state),
            state: m.state.clone(),
        };
        let mut out = self.broadcast(match_id, None, &skipped);
        if timeouts >= max {
            // Three in a row is not a slow player, it is an absent one; the
            // others should not wait a minute a lap for them.
            out.extend(self.forfeit(match_id, seat, EndReason::TimedOut, now));
        }
        // skip_turn has already moved play on, so whoever is next needs a
        // fresh clock, whether or not the match lost a player just now.
        if self.matches.contains_key(&match_id) {
            out.extend(self.advance(match_id, now, 0));
        }
        out
    }

    fn resign(&mut self, user: Uuid, now: u64) -> Vec<Out> {
        let Some(&match_id) = self.playing.get(&user) else {
            return Vec::new();
        };
        let seat = self.seat_of(match_id, user).expect("seated");
        if self.matches[&match_id].seats[usize::from(seat)].out {
            return Vec::new();
        }
        self.forfeit(match_id, seat, EndReason::Resigned, now)
    }

    /// Takes a player out of a match. The match continues while players from
    /// two sides remain, which in a four-player game can be well after the
    /// first departure; otherwise whoever is left wins.
    fn forfeit(&mut self, match_id: Uuid, seat: u8, reason: EndReason, now: u64) -> Vec<Out> {
        let m = self
            .matches
            .get_mut(&match_id)
            .expect("forfeiting from a live match");
        m.seats[usize::from(seat)].out = true;
        m.stats[usize::from(seat)].left = true;
        let departed = m.seats[usize::from(seat)].user;
        // The departed player is no longer in this game for any purpose:
        // they may queue again, and a reconnect finds nothing to resume.
        self.playing.remove(&departed);

        let m = &self.matches[&match_id];
        let active: Vec<u8> = (0..m.seats.len() as u8)
            .filter(|&i| !m.seats[usize::from(i)].out)
            .collect();
        let sides: BTreeSet<u8> = active.iter().map(|&p| side_of(&m.state, p)).collect();
        if sides.len() <= 1 {
            return self.finish(match_id, active, reason);
        }

        // Others play on. They learn this player has gone for good the same
        // way they learn of any absence, with no grace to wait out.
        let gone = ServerMsg::PlayerDisconnected {
            player: seat,
            grace_seconds: 0,
        };
        let mut out = self.broadcast(match_id, Some(departed), &gone);
        if self.matches[&match_id].state.turn == seat {
            let m = self.matches.get_mut(&match_id).expect("live");
            let turn = m.state.shot_number;
            m.state.skip_turn();
            let skipped = ServerMsg::TurnSkipped {
                turn,
                player: seat,
                hash: state_hash(&m.state),
                state: m.state.clone(),
            };
            out.extend(self.broadcast(match_id, None, &skipped));
            out.extend(self.advance(match_id, now, 0));
        }
        out
    }

    /// Moves play on to the next player still in the game and starts their
    /// clock. Seats that have forfeited are skipped with a `turn_skipped` each,
    /// so every client's copy of the state stays in step.
    fn advance(&mut self, match_id: Uuid, now: u64, allowance_ms: u64) -> Vec<Out> {
        let mut out = Vec::new();
        loop {
            let m = &self.matches[&match_id];
            let seat = m.state.turn;
            if m.state.status != Status::Playing || !m.seats[usize::from(seat)].out {
                break;
            }
            let m = self.matches.get_mut(&match_id).expect("live");
            let turn = m.state.shot_number;
            m.state.skip_turn();
            let skipped = ServerMsg::TurnSkipped {
                turn,
                player: seat,
                hash: state_hash(&m.state),
                state: m.state.clone(),
            };
            out.extend(self.broadcast(match_id, None, &skipped));
        }
        let turn_ms = self.timing.turn_ms;
        let m = self.matches.get_mut(&match_id).expect("live");
        m.deadline_ms = now + allowance_ms + turn_ms;
        out.extend(self.announce_turn(match_id, now));
        out
    }

    fn announce_turn(&self, match_id: Uuid, now: u64) -> Vec<Out> {
        let m = &self.matches[&match_id];
        let msg = ServerMsg::Turn {
            turn: m.state.shot_number,
            player: m.state.turn,
            remaining_ms: m.deadline_ms.saturating_sub(now),
        };
        self.broadcast(match_id, None, &msg)
    }

    fn finish_by_rules(&mut self, match_id: Uuid) -> Vec<Out> {
        let m = &self.matches[&match_id];
        let Status::Over { winners } = &m.state.status else {
            return Vec::new();
        };
        // A player who forfeited does not win on the rules afterwards, even if
        // their earlier points still top a Freestyle table.
        let winners = winners
            .iter()
            .copied()
            .filter(|&p| m.seats.get(usize::from(p)).is_some_and(|s| !s.out))
            .collect();
        self.finish(match_id, winners, EndReason::Finished)
    }

    fn finish(&mut self, match_id: Uuid, winners: Vec<u8>, reason: EndReason) -> Vec<Out> {
        // Rewards, rating and grants need the database, so the hub sends
        // them empty and `live` fills in each player's own copy.
        let msg = ServerMsg::GameOver {
            match_id: match_id.to_string(),
            winners: winners.clone(),
            reason,
            rewards: None,
            rating: None,
            grants: Vec::new(),
        };
        // Everybody who sat down hears the result, including anyone who
        // forfeited earlier: they are owed the ending of a game they were in.
        let mut out: Vec<Out> = self.matches[&match_id]
            .seats
            .iter()
            .filter_map(|s| self.to_opt(s.user, msg.clone()))
            .collect();
        for seat in &self.matches[&match_id].seats {
            if !self.online.contains_key(&seat.user) {
                self.missed_endings.insert(seat.user, (None, msg.clone()));
            }
        }

        let m = self
            .matches
            .remove(&match_id)
            .expect("finishing a live match");
        for seat in &m.seats {
            if self.playing.get(&seat.user) == Some(&match_id) {
                self.playing.remove(&seat.user);
            }
        }
        for seat in &m.seats {
            if !self.online.contains_key(&seat.user)
                && !self.in_lobby.contains_key(&seat.user)
                && !self.seated_anywhere(seat.user)
            {
                self.profiles.remove(&seat.user);
            }
        }
        let mut room_scored = None;
        if let Some((room_id, _)) = &m.room
            && let Some(lobby) = self.lobbies.get_mut(room_id)
        {
            lobby.match_id = None;
            // The room scoreboard: a game for everyone who sat down, a win for each winner.
            for (p, seat) in m.seats.iter().enumerate() {
                let entry = lobby.scores.entry(seat.user).or_insert((0, 0));
                entry.1 += 1;
                if winners.contains(&(p as u8)) {
                    entry.0 += 1;
                }
            }
            room_scored = Some(*room_id);
        }
        self.finished.push(FinishedMatch {
            match_id,
            mode: m.state.config.mode,
            players: m.seats.iter().map(|s| s.user).collect(),
            winners: winners
                .iter()
                .filter_map(|&p| m.seats.get(usize::from(p)).map(|s| s.user))
                .collect(),
            reason,
            kind: m.kind,
            room_id: m.room.map(|(id, _)| id),
            shots: m.state.shot_number,
            final_hash: state_hash(&m.state),
            started_at_ms: m.started_at_ms,
            sides: (0..m.seats.len() as u8)
                .map(|p| side_of(&m.state, p))
                .collect(),
            stats: m.stats,
        });
        if let Some(room_id) = room_scored {
            out.extend(self.room_update(room_id));
            // A room whose game just ended is in use: its idle time starts now.
            out.push(Out::Effect(Effect::TouchRoom { room_id }));
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn aim(
        &mut self,
        user: Uuid,
        turn: u32,
        place: i64,
        dir_x: i64,
        dir_y: i64,
        power: i32,
        now: u64,
    ) -> Vec<Out> {
        let Some(&match_id) = self.playing.get(&user) else {
            return Vec::new();
        };
        let Some(seat) = self.seat_of(match_id, user) else {
            return Vec::new();
        };
        let m = &self.matches[&match_id];
        // Only the player to move has an aim worth showing, and only for the
        // shot being aimed. Anything else is noise or a stale frame.
        if m.state.turn != seat || m.state.shot_number != turn {
            return Vec::new();
        }
        let limit = self.timing.aims_per_second;
        let presence = self
            .online
            .get_mut(&user)
            .expect("handle() checked the connection");
        if now.saturating_sub(presence.aim_window_start) >= 1000 {
            presence.aim_window_start = now;
            presence.aims_in_window = 0;
        }
        if presence.aims_in_window >= limit {
            return Vec::new();
        }
        presence.aims_in_window += 1;
        let msg = ServerMsg::OpponentAim {
            player: seat,
            place,
            dir_x,
            dir_y,
            power,
        };
        self.broadcast(match_id, Some(user), &msg)
    }

    fn emote(&self, user: Uuid, id: u16) -> Vec<Out> {
        let Some(&match_id) = self.playing.get(&user) else {
            return Vec::new();
        };
        let Some(seat) = self.seat_of(match_id, user) else {
            return Vec::new();
        };
        self.broadcast(match_id, Some(user), &ServerMsg::Emote { player: seat, id })
    }

    fn resume(&self, match_id: Uuid, user: Uuid, now: u64) -> Vec<Out> {
        let m = &self.matches[&match_id];
        let Some(you) = m.seats.iter().position(|s| s.user == user) else {
            return Vec::new();
        };
        self.to_opt(
            user,
            ServerMsg::StateResume {
                match_id: match_id.to_string(),
                you: you as u8,
                players: self.player_views(match_id),
                state: m.state.clone(),
                turn_seconds: self.turn_seconds(),
                remaining_ms: m.deadline_ms.saturating_sub(now),
            },
        )
        .into_iter()
        .collect()
    }

    // ---- addressing -------------------------------------------------------

    /// What the admin dashboard shows of the live matches.
    #[must_use]
    pub fn live_matches(&self) -> Vec<LiveMatch> {
        let mut out: Vec<LiveMatch> = self
            .matches
            .iter()
            .map(|(id, m)| LiveMatch {
                match_id: *id,
                room_code: m.room.as_ref().map(|(_, code)| code.clone()),
                mode: format!("{:?}", m.state.config.mode).to_lowercase(),
                players: m
                    .seats
                    .iter()
                    .enumerate()
                    .map(|(p, s)| LivePlayer {
                        name: self.player_view(p as u8, s.user).name,
                        user: s.user,
                        score: m.state.scores.get(p).copied().unwrap_or(0),
                        connected: self.online.contains_key(&s.user),
                        out: s.out,
                    })
                    .collect(),
                shots: m.state.shot_number,
                started_at_ms: m.started_at_ms,
            })
            .collect();
        out.sort_by_key(|m| std::cmp::Reverse(m.started_at_ms));
        out
    }

    /// Whether this player has a socket open now.
    #[must_use]
    pub fn is_online(&self, user: Uuid) -> bool {
        self.online.contains_key(&user)
    }

    /// How many players are connected right now.
    #[must_use]
    pub fn online_count(&self) -> usize {
        self.online.len()
    }

    fn player_view(&self, seat: u8, user: Uuid) -> PlayerView {
        let profile = self.profiles.get(&user);
        PlayerView {
            player: seat,
            public_id: profile.map_or_else(String::new, |p| p.public_id.clone()),
            name: profile.map_or_else(|| "Player".to_owned(), |p| p.name.clone()),
            striker_skin: profile.and_then(|p| p.striker_skin.clone()),
        }
    }

    fn player_views(&self, match_id: Uuid) -> Vec<PlayerView> {
        self.matches[&match_id]
            .seats
            .iter()
            .enumerate()
            .map(|(i, s)| self.player_view(i as u8, s.user))
            .collect()
    }

    /// To a user who is certainly connected (they just sent something).
    fn to(&self, user: Uuid, msg: ServerMsg) -> Out {
        Out::Send {
            conn: self.conn_of(user).unwrap_or_default(),
            user,
            msg,
        }
    }

    /// To a user if they are connected. Missed messages are not queued: a
    /// reconnect gets `state_resume`, which supersedes all of them.
    fn to_opt(&self, user: Uuid, msg: ServerMsg) -> Option<Out> {
        self.conn_of(user).map(|conn| Out::Send { conn, user, msg })
    }

    fn broadcast(&self, match_id: Uuid, except: Option<Uuid>, msg: &ServerMsg) -> Vec<Out> {
        let Some(m) = self.matches.get(&match_id) else {
            return Vec::new();
        };
        m.seats
            .iter()
            .filter(|s| Some(s.user) != except && !s.out)
            .filter_map(|s| self.to_opt(s.user, msg.clone()))
            .collect()
    }
}

/// Who a player is playing for: themselves in Freestyle, their colour in
/// Classic and Disc Pool. A match ends when one side is left.
fn side_of(state: &GameState, player: u8) -> u8 {
    match state.config.mode {
        Mode::Freestyle => player,
        Mode::Classic | Mode::DiscPool => state.team_of(player),
    }
}

#[cfg(test)]
mod tests;
