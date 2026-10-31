//! Tournament rooms in the hub (carrom-guys docs/api.md, "Tournament rooms";
//! ADR 0007): the start and its one card, the ready gates and walkovers,
//! withdrawals, spectating and the record.
//!
//! The knockout itself is carrom-core's `bracket`, which only this server
//! runs. What it cannot know lives here: the gates and their clocks, the
//! match ids, who is watching what, and the messages each change sends.
//! Pure like the rest of the hub: `now` comes in, effects go out.

use std::collections::{BTreeMap, BTreeSet};

use carrom_core::Mode;
use carrom_core::bracket::{Bracket, Entry, MAX_ENTRANTS, MIN_ENTRANTS, MatchAt};
use carrom_core::wire::{
    BracketMatchView, EndReason, MatchStatus, ServerMsg, SpectateEndReason, TournamentEnded,
    TournamentEntrant, TournamentStatus, TournamentView,
};
use uuid::Uuid;

use super::{
    CarromHub, ChargeResult, ConnId, Deal, Effect, MatchKind, Out, RoomClosed, RoomKind, error,
};
use crate::carrom::versions::Rules;

/// A tournament being played. Only a running one is kept like this: when it
/// ends it is frozen into its last view (`Lobby::last_cup`), which is all a
/// finished or abandoned tournament has left to say.
pub(super) struct Tournament {
    pub(super) id: Uuid,
    /// Who paid its card: whoever was host when it was charged.
    payer: Uuid,
    rules: Rules,
    mode: Mode,
    /// The members when it started, in seat order. Entrant `i` (the index
    /// the bracket draws) is `entrants[i]`.
    entrants: Vec<Uuid>,
    /// Each entrant's public id and name at the start, so the bracket still
    /// names someone who has left.
    names: Vec<(String, String)>,
    bracket: Bracket,
    /// The ready gates open now.
    gates: BTreeMap<MatchAt, Gate>,
    /// Every match id minted, from its gate on. Kept after the match, so a
    /// result in the bracket still names the match it was.
    ids: BTreeMap<MatchAt, Uuid>,
    /// Records written so far, so a write that lands late never replaces a
    /// newer one (`tournaments.version`).
    version: u32,
    started_at_ms: u64,
}

/// A tournament room's next tournament, minted at `room_start` and kept
/// until a tournament starts with it.
#[derive(Debug, Clone, Copy)]
pub(super) struct PendingCup {
    /// The tournament's id, and so its card's ledger key.
    id: Uuid,
    /// Whose card the key is charged to: the host who pressed start.
    payer: Uuid,
    /// The card is known to be taken: the start was refused after its charge.
    paid: bool,
}

struct Gate {
    deadline_ms: u64,
    /// The seeds who have said they are ready.
    ready: BTreeSet<u8>,
}

impl Tournament {
    fn seed_of(&self, user: Uuid) -> Option<u8> {
        let entrant = self.entrants.iter().position(|&u| u == user)?;
        self.bracket.seed_of(u8::try_from(entrant).ok()?)
    }

    fn user_of(&self, seed: u8) -> Option<Uuid> {
        let entrant = self.bracket.entrant(seed)?;
        self.entrants.get(usize::from(entrant)).copied()
    }

    pub(super) fn at_of(&self, match_id: Uuid) -> Option<MatchAt> {
        self.ids
            .iter()
            .find(|&(_, &id)| id == match_id)
            .map(|(&at, _)| at)
    }

    fn is_live(&self, match_id: Uuid) -> bool {
        self.at_of(match_id)
            .and_then(|at| self.bracket.get(at))
            .is_some_and(|m| m.live)
    }

    /// The two seeds of a match whose sides are both known.
    fn sides(&self, at: MatchAt) -> Option<(u8, u8)> {
        match self.bracket.get(at).map(|m| (m.a, m.b)) {
            Some((Entry::Seed(a), Entry::Seed(b))) => Some((a, b)),
            _ => None,
        }
    }

    /// Not knocked out and not withdrawn: someone with a match still to play.
    fn still_in(&self, user: Uuid) -> bool {
        self.seed_of(user).is_some_and(|seed| {
            !self.bracket.has_left(seed) && self.bracket.next_match(seed).is_some()
        })
    }
}

/// What the database keeps of a tournament (`tournaments`): written when it
/// starts, after every decided match, and when it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TournamentRecord {
    pub id: Uuid,
    pub room_id: Uuid,
    /// Who paid its card, and who a restart's refund goes to.
    pub payer: Uuid,
    pub rules: u32,
    pub mode: Mode,
    /// Seed order.
    pub entrants: Vec<Uuid>,
    pub status: TournamentStatus,
    pub ended: Option<TournamentEnded>,
    pub bracket: Bracket,
    pub view: TournamentView,
    /// The winner of a finished tournament, whose trophy this record is.
    pub champion: Option<Uuid>,
    pub version: u32,
    pub started_at_ms: u64,
}

/// A view as an abandoned tournament shows it: every match not decided is
/// left waiting, with no gate, clock or watchers, and nobody is champion.
/// Used by the hub when a room closes and at boot for a tournament a restart
/// interrupted.
pub fn abandoned_view(view: &mut TournamentView, ended: TournamentEnded) {
    view.status = TournamentStatus::Abandoned;
    view.ended = Some(ended);
    view.round = None;
    view.champion = None;
    view.standings.clear();
    for m in view.rounds.iter_mut().flatten() {
        if m.status != MatchStatus::Done {
            m.status = MatchStatus::Waiting;
            m.ready.clear();
            m.remaining_ms = None;
            m.watchers = 0;
        }
    }
}

/// The draw's seed: the tournament id is minted at random, so the draw is
/// too, and a test that knows the id knows the draw.
fn draw_seed(id: Uuid) -> u64 {
    let bits = id.as_u128();
    (bits as u64) ^ ((bits >> 64) as u64)
}

/// What a socket without the tournament screens hears about a tournament
/// room it sits in (api.md, "Older apps and the flag"). Released apps show
/// a code they do not know with its message, so it must read right alone.
pub(super) fn needs_update_in_room() -> ServerMsg {
    error(
        "room_needs_update",
        "You're in a tournament room. Update Carrom Guys to play in it.",
    )
}

fn cannot_spectate() -> ServerMsg {
    error(
        "cannot_spectate",
        "You can watch a live match of your own tournament while you are not playing one.",
    )
}

/// A watch: one socket's, so a reconnect forgets it.
pub(super) struct Watch {
    pub(super) conn: ConnId,
    pub(super) match_id: Uuid,
    pub(super) room_id: Uuid,
}

impl CarromHub {
    /// Follows the served `tournaments` flag. Off, a tournament room's start
    /// is refused; a tournament already running plays to its end.
    pub fn set_tournaments_open(&mut self, open: bool) {
        self.tournaments_open = open;
    }

    /// Whether this room has a tournament running now. Nobody joins one
    /// (`409 tournament_started`).
    #[must_use]
    pub fn tournament_running(&self, room_id: Uuid) -> bool {
        self.lobbies.get(&room_id).is_some_and(|l| l.cup.is_some())
    }

    /// The room's tournament as the admin dashboard lists it: its status and
    /// the round being played, the last one's when none is running.
    #[must_use]
    pub fn tournament_state(&self, room_id: Uuid) -> Option<(TournamentStatus, Option<u8>)> {
        let lobby = self.lobbies.get(&room_id)?;
        if let Some(cup) = &lobby.cup {
            return Some((TournamentStatus::Running, cup.bracket.current_round()));
        }
        lobby.last_cup.as_ref().map(|v| (v.status, v.round))
    }

    /// Whether the hub holds this room's lobby. After a restart it holds
    /// none until a member reconnects or something changes the room.
    #[must_use]
    pub fn has_lobby(&self, room_id: Uuid) -> bool {
        self.lobbies.contains_key(&room_id)
    }

    pub(super) fn is_cup_room(&self, room_id: Uuid) -> bool {
        self.lobbies
            .get(&room_id)
            .is_some_and(|l| l.snapshot.kind == RoomKind::Tournament)
    }

    /// Whether this socket's app has the tournament screens.
    pub(super) fn featured(&self, user: Uuid) -> bool {
        self.online
            .get(&user)
            .is_some_and(|p| p.features.tournaments)
    }

    fn to_featured(&self, user: Uuid, msg: ServerMsg) -> Option<Out> {
        self.online
            .get(&user)
            .filter(|p| p.features.tournaments)
            .map(|p| Out::Send {
                conn: p.conn,
                user,
                msg,
            })
    }

    /// An entrant with a match still to play, who could not answer its gate
    /// from a quick match.
    pub(super) fn entrant_still_in(&self, user: Uuid) -> bool {
        self.in_lobby
            .get(&user)
            .and_then(|room| self.lobbies.get(room))
            .and_then(|l| l.cup.as_deref())
            .is_some_and(|cup| cup.still_in(user))
    }

    // ---- starting ------------------------------------------------------

    /// `room_start` from the host of a tournament room: every refusal first,
    /// then the one card.
    pub(super) fn tournament_start(&mut self, user: Uuid, room_id: Uuid) -> Vec<Out> {
        if let Some(refusal) = self.why_not_cup(room_id) {
            return vec![self.to(user, refusal)];
        }
        let lobby = self.lobbies.get_mut(&room_id).expect("checked above");
        lobby.starting = true;
        // Minted once and kept until a tournament starts with it, so a start
        // refused after its charge and retried pays once, whoever is host by
        // then, and a restarted hub, which mints anew, never replays a key
        // already paid. A key nobody is known to have paid for (no card, or a
        // charge that failed) is the host's who pressed start: a new host
        // starts on their own card, never on someone who has since handed
        // over or left. A failed charge that did take a card is then a key no
        // tournament started on, which the next boot gives back.
        let pending = match lobby.pending_cup {
            Some(p) if p.paid || p.payer == user => p,
            _ => PendingCup {
                id: Uuid::new_v4(),
                payer: user,
                paid: false,
            },
        };
        lobby.pending_cup = Some(pending);
        vec![Out::Effect(Effect::ChargeTournamentCard {
            room_id,
            host: pending.payer,
            tournament_id: pending.id,
        })]
    }

    /// Everything that could stop a tournament starting, so that the host
    /// hears it before the card is charged, never after. Asked again once it
    /// is charged, because the room may have changed meanwhile.
    fn why_not_cup(&self, room_id: Uuid) -> Option<ServerMsg> {
        let lobby = self.lobbies.get(&room_id)?;
        let snap = &lobby.snapshot;
        if !self.tournaments_open {
            return Some(error(
                "feature_disabled",
                "tournaments are switched off right now",
            ));
        }
        if !self.featured(snap.host) {
            return Some(needs_update_in_room());
        }
        if lobby.cup.is_some() || lobby.starting {
            return Some(error(
                "already_playing",
                "this room's tournament has already started",
            ));
        }
        let present = snap.members.len();
        if present < usize::from(MIN_ENTRANTS) {
            return Some(error(
                "too_few_players",
                "a tournament needs at least 3 players",
            ));
        }
        if present > usize::from(MAX_ENTRANTS) {
            return Some(error("bad_players", "a tournament has 3 to 8 players"));
        }
        if let Some(refusal) = self.member_on_other_rules(snap) {
            return Some(refusal);
        }
        if snap.members.iter().any(|m| self.playing.contains_key(m)) {
            return Some(error(
                "already_playing",
                "someone in this room is still in another game",
            ));
        }
        None
    }

    /// The database's answer to [`Effect::ChargeTournamentCard`].
    pub fn tournament_charged(
        &mut self,
        room_id: Uuid,
        tournament_id: Uuid,
        result: ChargeResult,
        now: u64,
    ) -> Vec<Out> {
        let Some(lobby) = self.lobbies.get_mut(&room_id) else {
            return Vec::new();
        };
        // An answer for a start this lobby never asked for (the room was
        // closed and opened again while the charge was out).
        let Some(pending) = lobby.pending_cup.as_mut().filter(|p| p.id == tournament_id) else {
            return Vec::new();
        };
        if matches!(result, ChargeResult::Charged | ChargeResult::AlreadyCharged) {
            pending.paid = true;
        }
        lobby.starting = false;
        let host = lobby.snapshot.host;
        let refusal = match result {
            ChargeResult::Charged | ChargeResult::AlreadyCharged => {
                match self.why_not_cup(room_id) {
                    None => return self.begin_cup(room_id, now),
                    Some(refusal) => refusal,
                }
            }
            ChargeResult::NoCards => error("no_room_cards", "a tournament uses one room card"),
            ChargeResult::Failed => error("internal", "could not start the tournament; try again"),
        };
        self.to_opt(host, refusal).into_iter().collect()
    }

    /// Draws the bracket among the members present, in seat order, connected
    /// or not, and opens the first round's gates.
    fn begin_cup(&mut self, room_id: Uuid, now: u64) -> Vec<Out> {
        let lobby = &self.lobbies[&room_id];
        let Some(PendingCup { id, payer, .. }) = lobby.pending_cup else {
            return Vec::new();
        };
        let entrants = lobby.snapshot.members.clone();
        let (rules, mode, host) = (
            lobby.snapshot.rules,
            lobby.snapshot.mode,
            lobby.snapshot.host,
        );
        let drawn = u8::try_from(entrants.len())
            .ok()
            .and_then(|n| Bracket::draw(n, draw_seed(id)).ok());
        let Some(bracket) = drawn else {
            // why_not_cup counts the members first, so this is a bug if it
            // happens; the card stays with the pending id for a retry.
            return self
                .to_opt(
                    host,
                    error("bad_players", "a tournament has 3 to 8 players"),
                )
                .into_iter()
                .collect();
        };
        let names = entrants
            .iter()
            .map(|&u| {
                let view = self.player_view(0, u);
                (view.public_id, view.name)
            })
            .collect();
        let lobby = self.lobbies.get_mut(&room_id).expect("read above");
        lobby.pending_cup = None;
        lobby.last_cup = None;
        lobby.cup = Some(Box::new(Tournament {
            id,
            payer,
            rules,
            mode,
            entrants,
            names,
            bracket,
            gates: BTreeMap::new(),
            ids: BTreeMap::new(),
            version: 0,
            started_at_ms: now,
        }));
        let mut out = vec![Out::Effect(Effect::TouchRoom { room_id })];
        out.extend(self.cup_moved(room_id, now));
        out
    }

    // ---- the bracket moving --------------------------------------------

    /// The bracket changed: closes the gates of matches it decided, opens
    /// the gates of every match that can now be played (a whole round at
    /// once), finishes the tournament after its final, and tells the room
    /// and the database.
    pub(super) fn cup_moved(&mut self, room_id: Uuid, now: u64) -> Vec<Out> {
        let ready_ms = self.timing.tournament_ready_ms;
        let Some(cup) = self
            .lobbies
            .get_mut(&room_id)
            .and_then(|l| l.cup.as_deref_mut())
        else {
            return Vec::new();
        };
        cup.gates.retain(|&at, _| {
            cup.bracket
                .get(at)
                .is_some_and(|m| m.outcome.is_none() && !m.live)
        });
        if cup.bracket.is_over() {
            return self.conclude(room_id, now);
        }
        for at in cup.bracket.playable() {
            if !cup.gates.contains_key(&at) {
                cup.ids.entry(at).or_insert_with(Uuid::new_v4);
                cup.gates.insert(
                    at,
                    Gate {
                        deadline_ms: now + ready_ms,
                        ready: BTreeSet::new(),
                    },
                );
            }
        }
        let mut out: Vec<Out> = self.record(room_id, now).into_iter().collect();
        out.extend(self.cup_update(room_id, now));
        out
    }

    /// The final is decided: the champion's trophy is counted, and the
    /// tournament is frozen as the room's last until the host starts another.
    fn conclude(&mut self, room_id: Uuid, now: u64) -> Vec<Out> {
        let Some(mut cup) = self.lobbies.get_mut(&room_id).and_then(|l| l.cup.take()) else {
            return Vec::new();
        };
        let champion = cup.bracket.champion().and_then(|s| cup.user_of(s));
        if let Some(profile) = champion.and_then(|u| self.profiles.get_mut(&u)) {
            profile.tournament_trophies += 1;
        }
        let view = self.view_of(&cup, now);
        let record = record_of(
            &mut cup,
            room_id,
            TournamentStatus::Finished,
            None,
            view.clone(),
            champion,
        );
        if let Some(lobby) = self.lobbies.get_mut(&room_id) {
            lobby.last_cup = Some(Box::new(view));
        }
        let mut out = vec![record, Out::Effect(Effect::TouchRoom { room_id })];
        // The champion's trophy shows in the lobby's seats.
        out.extend(self.room_update(room_id));
        out.extend(self.cup_update(room_id, now));
        out
    }

    /// The room closed or emptied under a running tournament: it stops where
    /// it is, results so far kept, nobody crowned. Its watchers are told the
    /// watch is over, then every member sees it abandoned. Matches already
    /// being played go on, and their results go nowhere.
    pub(super) fn abandon_cup(&mut self, room_id: Uuid, why: RoomClosed) -> Vec<Out> {
        let Some(mut cup) = self.lobbies.get_mut(&room_id).and_then(|l| l.cup.take()) else {
            return Vec::new();
        };
        let ended = match why {
            RoomClosed::Emptied => TournamentEnded::EveryoneLeft,
            // A room never expires while its tournament runs, so an expiry
            // here closed it by hand in all but name.
            RoomClosed::ByAdmin | RoomClosed::Expired { .. } => TournamentEnded::Closed,
        };
        // An abandoned view carries no clocks, so the time does not matter.
        let mut view = self.view_of(&cup, 0);
        abandoned_view(&mut view, ended);
        let record = record_of(
            &mut cup,
            room_id,
            TournamentStatus::Abandoned,
            Some(ended),
            view.clone(),
            None,
        );
        if let Some(lobby) = self.lobbies.get_mut(&room_id) {
            lobby.last_cup = Some(Box::new(view));
        }
        let watchers: Vec<Uuid> = self
            .watching
            .iter()
            .filter(|(_, w)| w.room_id == room_id)
            .map(|(&u, _)| u)
            .collect();
        let mut out = vec![record];
        for user in watchers {
            out.extend(self.end_watch(user, SpectateEndReason::Left));
        }
        out.extend(self.cup_update(room_id, 0));
        out
    }

    /// A record of the running tournament for the database.
    fn record(&mut self, room_id: Uuid, now: u64) -> Option<Out> {
        let view = self.view_of(self.lobbies.get(&room_id)?.cup.as_deref()?, now);
        let cup = self.lobbies.get_mut(&room_id)?.cup.as_deref_mut()?;
        Some(record_of(
            cup,
            room_id,
            TournamentStatus::Running,
            None,
            view,
            None,
        ))
    }

    // ---- ready gates ----------------------------------------------------

    /// A player at their match's gate. The match is dealt as soon as both
    /// are; repeats and ids that are not one of the sender's open gates are
    /// ignored.
    pub(super) fn tournament_ready(&mut self, user: Uuid, match_id: &str, now: u64) -> Vec<Out> {
        let Ok(match_id) = Uuid::parse_str(match_id) else {
            return Vec::new();
        };
        let Some(&room_id) = self.in_lobby.get(&user) else {
            return Vec::new();
        };
        let Some(cup) = self
            .lobbies
            .get_mut(&room_id)
            .and_then(|l| l.cup.as_deref_mut())
        else {
            return Vec::new();
        };
        let (Some(at), Some(seed)) = (cup.at_of(match_id), cup.seed_of(user)) else {
            return Vec::new();
        };
        if !cup.sides(at).is_some_and(|(a, b)| seed == a || seed == b) {
            return Vec::new();
        }
        let Some(gate) = cup.gates.get_mut(&at) else {
            return Vec::new();
        };
        if !gate.ready.insert(seed) {
            return Vec::new();
        }
        if gate.ready.len() == 2 {
            self.deal_cup_match(room_id, at, now)
        } else {
            self.cup_update(room_id, now)
        }
    }

    /// Both players are ready: anyone of them watching is told their own
    /// match is coming, each gets `match_found`, and the room sees it live.
    fn deal_cup_match(&mut self, room_id: Uuid, at: MatchAt, now: u64) -> Vec<Out> {
        let Some(lobby) = self.lobbies.get(&room_id) else {
            return Vec::new();
        };
        let Some(cup) = lobby.cup.as_deref() else {
            return Vec::new();
        };
        let (Some((a, b)), Some(&match_id)) = (cup.sides(at), cup.ids.get(&at)) else {
            return Vec::new();
        };
        let (Some(ua), Some(ub)) = (cup.user_of(a), cup.user_of(b)) else {
            return Vec::new();
        };
        // An entrant still in can neither queue nor play another room's game,
        // so this is a bug if it happens; the gate stays as it is.
        if self.playing.contains_key(&ua) || self.playing.contains_key(&ub) {
            return Vec::new();
        }
        let deal = Deal {
            rules: cup.rules,
            mode: cup.mode,
            kind: MatchKind::Tournament,
            room: Some((room_id, lobby.snapshot.code.clone())),
        };
        let mut out = Vec::new();
        for user in [ua, ub] {
            out.extend(self.end_watch(user, SpectateEndReason::YourMatch));
        }
        match self.start_match(match_id, vec![ua, ub], deal, now) {
            Ok(found) => {
                if let Some(cup) = self
                    .lobbies
                    .get_mut(&room_id)
                    .and_then(|l| l.cup.as_deref_mut())
                {
                    cup.gates.remove(&at);
                    if let Err(error) = cup.bracket.start(at) {
                        tracing::error!(%error, %match_id, "a dealt tournament match was not playable");
                    }
                }
                out.extend(found);
                out.push(Out::Effect(Effect::TouchRoom { room_id }));
            }
            Err(refusal) => {
                tracing::error!(code = refusal.code, %match_id, "a tournament match could not be dealt");
            }
        }
        out.extend(self.cup_update(room_id, now));
        out
    }

    /// Gates whose time ran out: one player ready wins by walkover, none
    /// sends nobody through.
    pub(super) fn tick_gates(&mut self, now: u64) -> Vec<Out> {
        let mut rooms: Vec<Uuid> = self
            .lobbies
            .iter()
            .filter(|(_, l)| {
                l.cup
                    .as_ref()
                    .is_some_and(|c| c.gates.values().any(|g| now >= g.deadline_ms))
            })
            .map(|(&id, _)| id)
            .collect();
        rooms.sort_unstable();
        let mut out = Vec::new();
        for room_id in rooms {
            let due: Vec<(MatchAt, Vec<u8>)> = self.lobbies[&room_id]
                .cup
                .as_ref()
                .map(|c| {
                    c.gates
                        .iter()
                        .filter(|(_, g)| now >= g.deadline_ms)
                        .map(|(&at, g)| (at, g.ready.iter().copied().collect()))
                        .collect()
                })
                .unwrap_or_default();
            for (at, ready) in due {
                if ready.len() == 2 {
                    // Both said ready and the deal did not happen then.
                    out.extend(self.deal_cup_match(room_id, at, now));
                }
                let Some(cup) = self
                    .lobbies
                    .get_mut(&room_id)
                    .and_then(|l| l.cup.as_deref_mut())
                else {
                    break;
                };
                if cup.gates.remove(&at).is_none() {
                    continue;
                }
                let winner = match ready.as_slice() {
                    [one] => Some(*one),
                    _ => None,
                };
                if let Err(error) = cup.bracket.record_walkover(at, winner) {
                    tracing::error!(%error, "a closed gate could not be decided");
                }
            }
            out.extend(self.cup_moved(room_id, now));
        }
        out
    }

    // ---- results and withdrawals ---------------------------------------

    /// The winners a tournament match's `game_over` names: the one player
    /// the bracket sends through. A tied Freestyle board (two winners), or
    /// one nobody won, goes to the better seed. Otherwise both players of a
    /// tie would read a win, and its watchers that nobody went through,
    /// while the bracket moved one of them on. Any other match's winners are
    /// left as the board decided them.
    pub(super) fn one_through(&self, match_id: Uuid, winners: Vec<u8>) -> Vec<u8> {
        let Some(m) = self.matches.get(&match_id) else {
            return winners;
        };
        if m.kind != MatchKind::Tournament || winners.len() == 1 {
            return winners;
        }
        let Some(cup) = m
            .room
            .as_ref()
            .and_then(|(room_id, _)| self.lobbies.get(room_id))
            .and_then(|l| l.cup.as_deref())
        else {
            return winners;
        };
        let candidates: Vec<u8> = if winners.is_empty() {
            (0..m.seats.len() as u8).collect()
        } else {
            winners.clone()
        };
        candidates
            .into_iter()
            .filter_map(|seat| {
                let user = m.seats.get(usize::from(seat))?.user;
                Some((cup.seed_of(user)?, seat))
            })
            .min()
            .map_or(winners, |(_, seat)| vec![seat])
    }

    /// A tournament match ended. Its winner goes through, with the game's end
    /// reason and the score as the board showed it. A shared win (a tied
    /// Freestyle board) sends the better seed through: a knockout needs one
    /// winner, and seeds are drawn at random.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cup_match_over(
        &mut self,
        room_id: Uuid,
        match_id: Uuid,
        players: &[Uuid],
        winners: &[u8],
        reason: EndReason,
        score: [i32; 2],
        now: u64,
    ) -> Vec<Out> {
        let Some(cup) = self
            .lobbies
            .get_mut(&room_id)
            .and_then(|l| l.cup.as_deref_mut())
        else {
            return Vec::new();
        };
        if !cup.is_live(match_id) {
            return Vec::new();
        }
        let Some(at) = cup.at_of(match_id) else {
            return Vec::new();
        };
        let Some(seeds) = players
            .iter()
            .map(|&u| cup.seed_of(u))
            .collect::<Option<Vec<u8>>>()
        else {
            return Vec::new();
        };
        let candidates: Vec<u8> = if winners.is_empty() {
            (0..seeds.len() as u8).collect()
        } else {
            winners.to_vec()
        };
        let Some(winner) = candidates
            .iter()
            .filter_map(|&seat| seeds.get(usize::from(seat)).copied())
            .min()
        else {
            return Vec::new();
        };
        if let Err(error) = cup.bracket.record_played(at, winner, reason, score) {
            tracing::error!(%error, %match_id, "a tournament result could not be recorded");
        }
        self.cup_moved(room_id, now)
    }

    /// `user` is no longer a member of the tournament room (left, moved to
    /// another room, or taken out for their app's rules version): a watch of
    /// theirs ends, a live match of theirs is resigned, and every match of
    /// theirs not yet played is lost by walkover.
    pub(super) fn cup_member_left(&mut self, room_id: Uuid, user: Uuid, now: u64) -> Vec<Out> {
        let watched = self
            .watching
            .get(&user)
            .is_some_and(|w| w.room_id == room_id);
        let mut out = Vec::new();
        if watched {
            out.extend(self.end_watch(user, SpectateEndReason::Left));
        }
        let Some(cup) = self.lobbies.get(&room_id).and_then(|l| l.cup.as_deref()) else {
            return out;
        };
        let Some(seed) = cup.seed_of(user) else {
            if watched {
                out.extend(self.cup_update(room_id, now));
            }
            return out;
        };
        if cup.bracket.has_left(seed) {
            return out;
        }
        if let Some(&match_id) = self.playing.get(&user)
            && cup.is_live(match_id)
            && let Some(seat) = self.seat_of(match_id, user)
        {
            out.extend(self.forfeit(match_id, seat, EndReason::Resigned, now));
        }
        if let Some(cup) = self
            .lobbies
            .get_mut(&room_id)
            .and_then(|l| l.cup.as_deref_mut())
            && let Err(error) = cup.bracket.withdraw(seed)
        {
            tracing::error!(%error, "an entrant could not be withdrawn");
        }
        out.extend(self.cup_moved(room_id, now));
        out
    }

    // ---- spectating -----------------------------------------------------

    /// Watch a live match of this member's tournament, instead of any match
    /// watched before.
    pub(super) fn spectate(
        &mut self,
        user: Uuid,
        conn: ConnId,
        match_id: &str,
        now: u64,
    ) -> Vec<Out> {
        let Ok(match_id) = Uuid::parse_str(match_id) else {
            return vec![self.to(user, cannot_spectate())];
        };
        // Seated in a live match of their own: watching would split the
        // screen they are playing on.
        if !self.featured(user) || self.playing.contains_key(&user) {
            return vec![self.to(user, cannot_spectate())];
        }
        let Some(&room_id) = self.in_lobby.get(&user) else {
            return vec![self.to(user, cannot_spectate())];
        };
        let live = self
            .lobbies
            .get(&room_id)
            .and_then(|l| l.cup.as_deref())
            .is_some_and(|c| c.is_live(match_id));
        let Some(m) = self.matches.get(&match_id).filter(|_| live) else {
            return vec![self.to(user, cannot_spectate())];
        };
        // A member's app plays the room's rules (others are taken out), but
        // a watcher must be able to replay what it is sent.
        if self.online.get(&user).map(|p| p.rules) != Some(m.rules()) {
            return vec![self.to(user, cannot_spectate())];
        }
        let snapshot = ServerMsg::SpectateSnapshot {
            match_id: match_id.to_string(),
            players: self.player_views(match_id),
            state: m.state().clone(),
            turn_seconds: self.turn_seconds(),
            remaining_ms: m.deadline_ms.saturating_sub(now),
            rules: m.table.played_by(),
        };
        let before = self.watching.insert(
            user,
            Watch {
                conn,
                match_id,
                room_id,
            },
        );
        let mut out = vec![self.to(user, snapshot)];
        if before.map(|w| w.match_id) != Some(match_id) {
            out.extend(self.cup_update(room_id, now));
        }
        out
    }

    /// Stops watching. Nothing comes back to the watcher but the room's new
    /// watcher count.
    pub(super) fn spectate_stop(&mut self, user: Uuid, now: u64) -> Vec<Out> {
        match self.watching.remove(&user) {
            Some(watch) => self.cup_update(watch.room_id, now),
            None => Vec::new(),
        }
    }

    /// The server stops a watch and says why.
    fn end_watch(&mut self, user: Uuid, reason: SpectateEndReason) -> Vec<Out> {
        let Some(watch) = self.watching.remove(&user) else {
            return Vec::new();
        };
        let msg = ServerMsg::SpectateEnd {
            match_id: watch.match_id.to_string(),
            reason,
        };
        self.online
            .get(&user)
            .filter(|p| p.conn == watch.conn)
            .map(|p| Out::Send {
                conn: p.conn,
                user,
                msg,
            })
            .into_iter()
            .collect()
    }

    /// What a match's players were just sent, to its watchers too.
    pub(super) fn watchers_of(&self, match_id: Uuid, rules: Rules, msg: &ServerMsg) -> Vec<Out> {
        let mut watchers: Vec<(&Uuid, &Watch)> = self
            .watching
            .iter()
            .filter(|(_, w)| w.match_id == match_id)
            .collect();
        watchers.sort_unstable_by_key(|(u, _)| **u);
        watchers
            .into_iter()
            .filter_map(|(&user, w)| {
                let p = self.online.get(&user)?;
                (p.conn == w.conn && p.rules == rules && p.features.tournaments).then(|| {
                    Out::Send {
                        conn: p.conn,
                        user,
                        msg: ServerMsg::Spectated {
                            match_id: match_id.to_string(),
                            event: Box::new(msg.clone()),
                        },
                    }
                })
            })
            .collect()
    }

    /// The match ended: its watchers get its `game_over`, then that the
    /// watch is over.
    pub(super) fn watch_over(&mut self, match_id: Uuid, rules: Rules, msg: &ServerMsg) -> Vec<Out> {
        let mut out = self.watchers_of(match_id, rules, msg);
        let mut watchers: Vec<Uuid> = self
            .watching
            .iter()
            .filter(|(_, w)| w.match_id == match_id)
            .map(|(&u, _)| u)
            .collect();
        watchers.sort_unstable();
        for user in watchers {
            out.extend(self.end_watch(user, SpectateEndReason::Over));
        }
        out
    }

    // ---- what the room is told -----------------------------------------

    /// The room's tournament as it stands, running or last.
    fn cup_msg(&self, room_id: Uuid, now: u64) -> Option<ServerMsg> {
        let lobby = self.lobbies.get(&room_id)?;
        let tournament = match (&lobby.cup, &lobby.last_cup) {
            (Some(cup), _) => self.view_of(cup, now),
            (None, Some(last)) => (**last).clone(),
            (None, None) => return None,
        };
        Some(ServerMsg::TournamentUpdate {
            room_id: room_id.to_string(),
            tournament,
        })
    }

    /// `tournament_update` to every member whose app has the screens.
    pub(super) fn cup_update(&self, room_id: Uuid, now: u64) -> Vec<Out> {
        let (Some(lobby), Some(msg)) = (self.lobbies.get(&room_id), self.cup_msg(room_id, now))
        else {
            return Vec::new();
        };
        lobby
            .snapshot
            .members
            .iter()
            .filter(|&&u| self.in_lobby.get(&u) == Some(&room_id))
            .filter_map(|&u| self.to_featured(u, msg.clone()))
            .collect()
    }

    /// What one socket of a tournament room's member hears on connecting or
    /// asking again: `tournament_update` after the `room_update` the caller
    /// sends, or, for an app without the screens, why it hears nothing.
    pub(super) fn cup_hello(&self, room_id: Uuid, user: Uuid, now: u64) -> Vec<Out> {
        if !self.featured(user) {
            return self
                .to_opt(user, needs_update_in_room())
                .into_iter()
                .collect();
        }
        self.cup_msg(room_id, now)
            .and_then(|msg| self.to_featured(user, msg))
            .into_iter()
            .collect()
    }

    /// The whole knockout as `tournament_update` shows it, with what only the
    /// hub knows filled in: gates, match ids, who is ready, time left and
    /// watchers.
    fn view_of(&self, cup: &Tournament, now: u64) -> TournamentView {
        let mut rounds = cup.bracket.views();
        for (&at, &id) in &cup.ids {
            let watchers = self.watching.values().filter(|w| w.match_id == id).count() as u32;
            if let Some(view) = slot(&mut rounds, at) {
                view.match_id = Some(id.to_string());
                if view.status == MatchStatus::Playing {
                    view.watchers = watchers;
                }
            }
        }
        for (&at, gate) in &cup.gates {
            if let Some(view) = slot(&mut rounds, at) {
                view.status = MatchStatus::ReadyCheck;
                view.ready = gate.ready.iter().copied().collect();
                view.remaining_ms = Some(gate.deadline_ms.saturating_sub(now));
            }
        }
        let over = cup.bracket.is_over();
        let entrants = (1..=cup.bracket.entrants())
            .map(|seed| {
                let (public_id, name) = cup
                    .bracket
                    .entrant(seed)
                    .and_then(|e| cup.names.get(usize::from(e)))
                    .cloned()
                    .unwrap_or_else(|| (String::new(), "Player".to_owned()));
                TournamentEntrant {
                    seed,
                    public_id,
                    name,
                    left: cup.bracket.has_left(seed),
                }
            })
            .collect();
        TournamentView {
            id: cup.id.to_string(),
            status: if over {
                TournamentStatus::Finished
            } else {
                TournamentStatus::Running
            },
            mode: cup.mode,
            entrants,
            rounds,
            round: cup.bracket.current_round(),
            champion: if over { cup.bracket.champion() } else { None },
            standings: if over {
                cup.bracket.standings()
            } else {
                Vec::new()
            },
            ended: None,
        }
    }
}

fn slot(rounds: &mut [Vec<BracketMatchView>], at: MatchAt) -> Option<&mut BracketMatchView> {
    rounds
        .get_mut(usize::from(at.round))?
        .get_mut(usize::from(at.index))
}

fn record_of(
    cup: &mut Tournament,
    room_id: Uuid,
    status: TournamentStatus,
    ended: Option<TournamentEnded>,
    view: TournamentView,
    champion: Option<Uuid>,
) -> Out {
    cup.version += 1;
    Out::Effect(Effect::RecordTournament(Box::new(TournamentRecord {
        id: cup.id,
        room_id,
        payer: cup.payer,
        rules: cup.rules.number(),
        mode: cup.mode,
        entrants: (1..=cup.bracket.entrants())
            .filter_map(|s| cup.user_of(s))
            .collect(),
        status,
        ended,
        bracket: cup.bracket.clone(),
        view,
        champion,
        version: cup.version,
        started_at_ms: cup.started_at_ms,
    })))
}
