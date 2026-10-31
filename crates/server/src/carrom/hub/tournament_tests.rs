//! Every rule of a tournament room the hub enforces, by name, with time as a
//! plain number (carrom-guys docs/api.md, "Tournament rooms").

use carrom_core::wire::{
    self, ClientMsg, Decided, EndReason, MatchStatus, RoomKind, ServerMsg, SpectateEndReason,
    TournamentEnded, TournamentStatus, TournamentView,
};
use carrom_core::{Mode, ShotInput};
use uuid::Uuid;

use super::*;
use crate::carrom::versions::Rules;

const ROOM: Uuid = Uuid::from_u128(0x70_0A11);
const GATE_MS: u64 = 60_000;

const BREAK: ShotInput = ShotInput {
    place: 0,
    dir_x: 0,
    dir_y: 1000,
    power: 1000,
};

fn user(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn public_id(n: u128) -> String {
    format!("P{n:05}")
}

fn profile(n: u128) -> Profile {
    Profile {
        public_id: public_id(n),
        name: format!("Player {n}"),
        striker_skin: None,
        tournament_trophies: 0,
    }
}

const WITH_SCREENS: Features = Features { tournaments: true };

/// User `n` on connection `n`, from a new app that has the tournament screens.
fn featured(hub: &mut CarromHub, n: u128, now: u64) -> Vec<Out> {
    hub.connect(
        user(n),
        n as ConnId,
        profile(n),
        Rules::NEWEST,
        WITH_SCREENS,
        now,
    )
}

/// User `n` from an app released before tournament rooms.
fn older_app(hub: &mut CarromHub, n: u128, now: u64) -> Vec<Out> {
    hub.connect(
        user(n),
        n as ConnId,
        profile(n),
        Rules::NEWEST,
        Features::default(),
        now,
    )
}

fn send(hub: &mut CarromHub, n: u128, msg: ClientMsg, now: u64) -> Vec<Out> {
    hub.handle(user(n), n as ConnId, msg, now)
}

fn to(out: &[Out], n: u128) -> Vec<ServerMsg> {
    out.iter()
        .filter_map(|o| match o {
            Out::Send { user: u, msg, .. } if *u == user(n) => Some(msg.clone()),
            _ => None,
        })
        .collect()
}

fn errors(out: &[Out], n: u128) -> Vec<String> {
    to(out, n)
        .into_iter()
        .filter_map(|m| match m {
            ServerMsg::Error { code, .. } => Some(code),
            _ => None,
        })
        .collect()
}

fn effects(out: &[Out]) -> Vec<Effect> {
    out.iter()
        .filter_map(|o| match o {
            Out::Effect(e) => Some(e.clone()),
            _ => None,
        })
        .collect()
}

fn cup_room(members: &[u128], seats: u8) -> RoomSnapshot {
    RoomSnapshot {
        id: ROOM,
        code: "T0URN".to_owned(),
        host: user(members[0]),
        seats,
        mode: Mode::Freestyle,
        members: members.iter().map(|&n| user(n)).collect(),
        rules: Rules::NEWEST,
        kind: RoomKind::Tournament,
    }
}

/// A hub with tournaments open and users `1..=n` online with the screens,
/// in a tournament room of 8 seats.
fn room_of(n: u128) -> CarromHub {
    let mut hub = CarromHub::default();
    hub.set_tournaments_open(true);
    for i in 1..=n {
        featured(&mut hub, i, 0);
    }
    let members: Vec<u128> = (1..=n).collect();
    hub.sync_room(cup_room(&members, 8), Vec::new(), 0);
    hub
}

fn room_start(hub: &mut CarromHub, n: u128, now: u64) -> Vec<Out> {
    send(
        hub,
        n,
        ClientMsg::RoomStart {
            room_id: ROOM.to_string(),
            mode: Some(Mode::Classic),
        },
        now,
    )
}

/// The tournament id a start asked a card for.
fn charge_of(out: &[Out]) -> Uuid {
    match out {
        [
            Out::Effect(Effect::ChargeTournamentCard {
                tournament_id,
                room_id,
                ..
            }),
        ] if *room_id == ROOM => *tournament_id,
        _ => panic!("a start that passed its checks asks for one card and nothing else: {out:?}"),
    }
}

/// The host (user 1) starts it and the card is charged.
fn started(hub: &mut CarromHub, now: u64) -> (Uuid, Vec<Out>) {
    let id = charge_of(&room_start(hub, 1, now));
    (
        id,
        hub.tournament_charged(ROOM, id, ChargeResult::Charged, now),
    )
}

/// The newest `tournament_update` user `n` was sent.
fn cup(out: &[Out], n: u128) -> Option<TournamentView> {
    to(out, n).into_iter().rev().find_map(|m| match m {
        ServerMsg::TournamentUpdate { tournament, .. } => Some(tournament),
        _ => None,
    })
}

/// The user holding `seed`.
fn holder(view: &TournamentView, seed: u8) -> u128 {
    let entrant = &view.entrants[usize::from(seed) - 1];
    assert_eq!(entrant.seed, seed, "entrants are in seed order");
    entrant.public_id[1..].parse().expect("a test public id")
}

/// Every open gate: its match id and its two players.
fn gates(view: &TournamentView) -> Vec<(String, u128, u128)> {
    view.rounds
        .iter()
        .flatten()
        .filter(|m| m.status == MatchStatus::ReadyCheck)
        .map(|m| {
            (
                m.match_id.clone().expect("a gate has its match id"),
                holder(view, m.a.unwrap()),
                holder(view, m.b.unwrap()),
            )
        })
        .collect()
}

fn ready(hub: &mut CarromHub, n: u128, match_id: &str, now: u64) -> Vec<Out> {
    send(
        hub,
        n,
        ClientMsg::TournamentReady {
            match_id: match_id.to_owned(),
        },
        now,
    )
}

/// Both players of every open gate say ready; returns what each deal sent.
fn deal_all(hub: &mut CarromHub, view: &TournamentView, now: u64) -> Vec<Out> {
    let mut out = Vec::new();
    for (match_id, a, b) in gates(view) {
        out.extend(ready(hub, a, &match_id, now));
        out.extend(ready(hub, b, &match_id, now));
    }
    out
}

/// Every live match's `b` player resigns, so every `a` goes through.
fn a_wins_all(hub: &mut CarromHub, view: &TournamentView, now: u64) -> Vec<Out> {
    let mut out = Vec::new();
    for m in view.rounds.iter().flatten() {
        if m.status == MatchStatus::Playing {
            out.extend(send(
                hub,
                holder(view, m.b.unwrap()),
                ClientMsg::Resign,
                now,
            ));
        }
    }
    out
}

fn records(out: &[Out]) -> Vec<TournamentRecord> {
    effects(out)
        .into_iter()
        .filter_map(|e| match e {
            Effect::RecordTournament(r) => Some(*r),
            _ => None,
        })
        .collect()
}

// ---- starting -------------------------------------------------------------

#[test]
fn a_tournament_needs_three_members_and_asks_for_one_card_before_anything_else() {
    let mut hub = room_of(2);
    assert_eq!(
        errors(&room_start(&mut hub, 1, 10), 1),
        vec!["too_few_players"],
        "two is a friendly, not a tournament"
    );
    featured(&mut hub, 3, 20);
    hub.sync_room(cup_room(&[1, 2, 3], 8), Vec::new(), 20);
    let out = room_start(&mut hub, 1, 30);
    let id = charge_of(&out);
    assert!(
        !hub.is_playing(user(1)) && !hub.tournament_running(ROOM),
        "nothing starts until the card is paid for"
    );
    assert_eq!(
        effects(&out),
        vec![Effect::ChargeTournamentCard {
            room_id: ROOM,
            host: user(1),
            tournament_id: id,
        }],
        "one card, from the host, under the tournament's own id"
    );
}

#[test]
fn every_refusal_is_answered_before_the_card_is_charged() {
    // The flag is off.
    let mut hub = room_of(3);
    hub.set_tournaments_open(false);
    let out = room_start(&mut hub, 1, 10);
    assert_eq!(errors(&out, 1), vec!["feature_disabled"], "{out:?}");
    assert!(
        effects(&out).is_empty(),
        "no card while tournaments are off"
    );

    // Only the host starts it.
    let mut hub = room_of(3);
    assert_eq!(errors(&room_start(&mut hub, 2, 10), 2), vec!["not_host"]);

    // The host's own app has no tournament screens.
    let mut hub = room_of(3);
    older_app(&mut hub, 1, 5);
    let out = room_start(&mut hub, 1, 10);
    assert_eq!(errors(&out, 1), vec!["room_needs_update"], "{out:?}");
    assert!(effects(&out).is_empty());

    // A member's app is on another rules version (one the room has not yet
    // taken out: the leave is carried out by the database).
    let mut hub = room_of(3);
    hub.online.get_mut(&user(3)).unwrap().rules = Rules::V1;
    let out = room_start(&mut hub, 1, 10);
    assert_eq!(errors(&out, 1), vec!["rules_mismatch"], "{out:?}");
    assert!(effects(&out).is_empty());

    // A member is still in a game elsewhere.
    let mut hub = room_of(3);
    hub.playing.insert(user(2), Uuid::from_u128(99));
    let out = room_start(&mut hub, 1, 10);
    assert_eq!(errors(&out, 1), vec!["already_playing"], "{out:?}");
    assert!(effects(&out).is_empty());

    // One is already running here.
    let mut hub = room_of(3);
    started(&mut hub, 10);
    let out = room_start(&mut hub, 1, 20);
    assert_eq!(errors(&out, 1), vec!["already_playing"], "{out:?}");
    assert!(
        effects(&out).is_empty(),
        "a running tournament takes no second card"
    );
}

#[test]
fn a_host_with_no_room_card_starts_nothing_and_a_retry_pays_once() {
    let mut hub = room_of(3);
    let id = charge_of(&room_start(&mut hub, 1, 10));
    let out = hub.tournament_charged(ROOM, id, ChargeResult::NoCards, 20);
    assert_eq!(errors(&out, 1), vec!["no_room_cards"]);
    assert!(!hub.tournament_running(ROOM));
    assert_eq!(
        charge_of(&room_start(&mut hub, 1, 30)),
        id,
        "the retry asks under the same key, so a card charged once is never taken twice"
    );
}

#[test]
fn a_new_host_after_a_start_that_paid_nothing_pays_with_their_own_card() {
    let mut hub = room_of(3);
    let unpaid = charge_of(&room_start(&mut hub, 1, 10));
    hub.tournament_charged(ROOM, unpaid, ChargeResult::NoCards, 20);
    // The host hands the room to user 2 (or leaves, which does the same).
    let mut snapshot = cup_room(&[1, 2, 3], 8);
    snapshot.host = user(2);
    hub.sync_room(snapshot, Vec::new(), 25);
    let out = room_start(&mut hub, 2, 30);
    let fresh = charge_of(&out);
    assert_eq!(
        effects(&out),
        vec![Effect::ChargeTournamentCard {
            room_id: ROOM,
            host: user(2),
            tournament_id: fresh,
        }],
        "the new host's start charges the new host, never the one who handed over"
    );
    assert_ne!(
        fresh, unpaid,
        "under a key of their own: nobody paid the old one"
    );
}

#[test]
fn a_card_already_paid_carries_its_tournament_to_a_new_host_without_a_second_charge() {
    let mut hub = room_of(3);
    let paid = charge_of(&room_start(&mut hub, 1, 10));
    // A member leaves while the charge is out, so the start is refused after it.
    hub.sync_room(cup_room(&[1, 2], 8), Vec::new(), 15);
    hub.tournament_charged(ROOM, paid, ChargeResult::Charged, 20);
    let mut snapshot = cup_room(&[1, 2, 3], 8);
    snapshot.host = user(2);
    hub.sync_room(snapshot, Vec::new(), 25);
    assert_eq!(
        effects(&room_start(&mut hub, 2, 30)),
        vec![Effect::ChargeTournamentCard {
            room_id: ROOM,
            host: user(1),
            tournament_id: paid,
        }],
        "the card already taken is replayed, so the tournament costs one card in all"
    );
    let out = hub.tournament_charged(ROOM, paid, ChargeResult::AlreadyCharged, 40);
    assert!(hub.tournament_running(ROOM));
    assert_eq!(
        records(&out).first().map(|r| r.payer),
        Some(user(1)),
        "and its record names who paid, whom a restart refunds"
    );
}

#[test]
fn a_start_refused_after_its_card_was_charged_is_retried_on_the_same_card() {
    let mut hub = room_of(3);
    let id = charge_of(&room_start(&mut hub, 1, 10));
    // A member leaves while the charge is out.
    hub.sync_room(cup_room(&[1, 2], 8), Vec::new(), 15);
    let out = hub.tournament_charged(ROOM, id, ChargeResult::Charged, 20);
    assert_eq!(
        errors(&out, 1),
        vec!["too_few_players"],
        "every refusal is asked again after the charge: {out:?}"
    );
    hub.sync_room(cup_room(&[1, 2, 3], 8), Vec::new(), 25);
    let retry = charge_of(&room_start(&mut hub, 1, 30));
    assert_eq!(retry, id, "the paid id is kept for the retry");
    let out = hub.tournament_charged(ROOM, retry, ChargeResult::AlreadyCharged, 40);
    assert!(
        cup(&out, 1).is_some(),
        "the retry starts on the card already paid"
    );
    assert!(hub.tournament_running(ROOM));
}

#[test]
fn the_draw_is_the_servers_with_byes_up_to_the_next_power_of_two() {
    for (n, size, byes) in [(3u128, 4usize, 1usize), (5, 8, 3), (8, 8, 0)] {
        let mut hub = room_of(n);
        let (id, out) = started(&mut hub, 10);
        let view = cup(&out, 1).expect("every member sees the draw");
        assert_eq!(
            view.id,
            id.to_string(),
            "the view names the tournament charged for"
        );
        assert_eq!(view.status, TournamentStatus::Running);
        assert_eq!(
            view.mode,
            Mode::Freestyle,
            "the room's mode, whatever room_start said"
        );
        assert_eq!(
            view.entrants.len() as u128,
            n,
            "everyone in the room enters"
        );
        let mut seeded: Vec<u128> = (1..=n as u8).map(|s| holder(&view, s)).collect();
        seeded.sort_unstable();
        assert_eq!(
            seeded,
            (1..=n).collect::<Vec<_>>(),
            "each member holds one seed"
        );
        assert_eq!(
            view.rounds[0].len() * 2,
            size,
            "{n} players fill a bracket of {size}"
        );
        let bye_count = view.rounds[0]
            .iter()
            .filter(|m| m.result.as_ref().is_some_and(|r| r.how == Decided::Bye))
            .count();
        assert_eq!(bye_count, byes, "{n} players: {byes} byes");
        assert_eq!(
            gates(&view).len(),
            (n as usize - byes) / 2,
            "every first-round match with two players opens its gate at once"
        );
        for m in view.rounds[0]
            .iter()
            .filter(|m| m.status == MatchStatus::ReadyCheck)
        {
            assert_eq!(m.remaining_ms, Some(GATE_MS), "a gate opens with 60 s");
        }
        for member in 1..=n {
            assert!(cup(&out, member).is_some(), "member {member} sees the draw");
        }
    }
}

#[test]
fn the_seeds_are_drawn_at_random() {
    let orders: std::collections::BTreeSet<Vec<u128>> = (0..12)
        .map(|_| {
            let mut hub = room_of(8);
            let (_, out) = started(&mut hub, 10);
            let view = cup(&out, 1).unwrap();
            (1..=8).map(|s| holder(&view, s)).collect()
        })
        .collect();
    assert!(
        orders.len() > 1,
        "the same eight in the same seats are drawn differently: the order is the server's draw"
    );
}

// ---- gates ------------------------------------------------------------------

#[test]
fn a_match_is_dealt_as_soon_as_both_players_are_ready_and_not_before() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 10);
    let view = cup(&out, 1).unwrap();
    let (match_id, a, b) = gates(&view)[0].clone();

    let one = ready(&mut hub, a, &match_id, 20);
    assert!(
        !to(&one, a)
            .iter()
            .any(|m| matches!(m, ServerMsg::MatchFound { .. })),
        "one ready player is not a match"
    );
    let shown = cup(&one, b).expect("everyone sees who is ready");
    let gate = shown.rounds[0]
        .iter()
        .find(|m| m.match_id.as_deref() == Some(&match_id))
        .unwrap();
    assert_eq!(gate.ready.len(), 1);
    assert_eq!(
        gate.remaining_ms,
        Some(GATE_MS - 10),
        "the gate's clock is relative"
    );
    assert!(
        ready(&mut hub, a, &match_id, 25).is_empty(),
        "saying ready twice changes nothing"
    );
    assert!(
        ready(&mut hub, 99, &match_id, 25).is_empty(),
        "a stranger's ready is ignored"
    );

    let dealt = ready(&mut hub, b, &match_id, 30);
    for n in [a, b] {
        let found = to(&dealt, n).into_iter().find_map(|m| match m {
            ServerMsg::MatchFound {
                match_id: id,
                kind,
                room_code,
                players,
                ..
            } => Some((id, kind, room_code, players.len())),
            _ => None,
        });
        assert_eq!(
            found,
            Some((
                match_id.clone(),
                Some(wire::MatchKind::Tournament),
                Some("T0URN".to_owned()),
                2
            )),
            "player {n} is dealt a 1-against-1 tournament match with the room's code"
        );
    }
    let live = cup(&dealt, 3).unwrap();
    assert!(
        live.rounds[0]
            .iter()
            .any(|m| m.match_id.as_deref() == Some(&match_id) && m.status == MatchStatus::Playing),
        "every member sees it live"
    );
}

#[test]
fn a_gate_missed_by_one_is_a_walkover_and_by_both_sends_nobody_through() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let all = gates(&view);
    let (first, a, _) = all[0].clone();
    ready(&mut hub, a, &first, 1_000);
    assert!(
        cup(&hub.tick(GATE_MS - 1), 1).is_none(),
        "the gate is still open a millisecond before it closes"
    );
    let closed = hub.tick(GATE_MS);
    let view = cup(&closed, 1).expect("everyone sees the gates close");
    let results: Vec<(Option<u128>, Decided)> = view.rounds[0]
        .iter()
        .map(|m| {
            let r = m.result.as_ref().expect("both gates closed");
            (r.winner.map(|s| holder(&view, s)), r.how)
        })
        .collect();
    assert!(
        results.contains(&(Some(a), Decided::Walkover)),
        "the one who came wins by walkover: {results:?}"
    );
    assert!(
        results.contains(&(None, Decided::NoWinner)),
        "nobody came to the other, so nobody goes through: {results:?}"
    );
    // Then the final is a bye for the walkover's winner, and that is the end.
    assert_eq!(view.status, TournamentStatus::Finished);
    assert_eq!(view.champion.map(|s| holder(&view, s)), Some(a));
}

#[test]
fn a_player_not_connected_is_simply_not_ready() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let (match_id, a, b) = gates(&view)[0].clone();
    hub.disconnect(user(b), b as ConnId, 10);
    ready(&mut hub, a, &match_id, 20);
    let view = cup(&hub.tick(GATE_MS), a).unwrap();
    let decided = view.rounds[0]
        .iter()
        .find(|m| m.match_id.as_deref() == Some(&match_id))
        .and_then(|m| m.result.clone())
        .unwrap();
    assert_eq!(
        (decided.winner.map(|s| holder(&view, s)), decided.how),
        (Some(a), Decided::Walkover)
    );
}

#[test]
fn the_next_round_opens_only_when_every_match_of_this_one_is_decided() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let dealt = deal_all(&mut hub, &view, 10);
    let live = cup(&dealt, 1).unwrap();
    let first = live.rounds[0]
        .iter()
        .find(|m| m.status == MatchStatus::Playing)
        .unwrap();
    let after_one = send(
        &mut hub,
        holder(&live, first.b.unwrap()),
        ClientMsg::Resign,
        20,
    );
    let view = cup(&after_one, 1).unwrap();
    assert_eq!(view.round, Some(0), "one result does not open the final");
    assert!(gates(&view).is_empty(), "the early winner waits");
    let after_both = a_wins_all(&mut hub, &view, 30);
    let view = cup(&after_both, 1).unwrap();
    assert_eq!(view.round, Some(1), "the round is done, so the final opens");
    assert_eq!(gates(&view).len(), 1, "with its gate open at once");
}

// ---- results, the end and trophies ---------------------------------------

#[test]
fn a_tournament_match_settles_like_a_friendly_and_its_result_goes_into_the_bracket() {
    let mut hub = room_of(3);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let dealt = deal_all(&mut hub, &view, 10);
    let live = cup(&dealt, 1).unwrap();
    let m = live.rounds[0]
        .iter()
        .find(|m| m.status == MatchStatus::Playing)
        .unwrap()
        .clone();
    let (a, b) = (holder(&live, m.a.unwrap()), holder(&live, m.b.unwrap()));
    send(
        &mut hub,
        a,
        ClientMsg::Shoot {
            turn: 0,
            shot: BREAK,
        },
        20,
    );
    let over = send(&mut hub, b, ClientMsg::Resign, 30);
    let finished = hub.take_finished();
    assert_eq!(
        finished.iter().map(|f| f.kind).collect::<Vec<_>>(),
        vec![MatchKind::Tournament],
        "what a match pays is its kind"
    );
    assert!(
        !MatchKind::Tournament.pays(),
        "a tournament match pays nothing"
    );
    assert_eq!(finished[0].room_id, Some(ROOM));
    let view = cup(&over, 1).unwrap();
    let result = view.rounds[0]
        .iter()
        .find(|x| x.match_id == m.match_id)
        .and_then(|x| x.result.clone())
        .unwrap();
    assert_eq!(result.winner.map(|s| holder(&view, s)), Some(a));
    assert_eq!(result.how, Decided::Played);
    assert_eq!(result.reason, Some(EndReason::Resigned));
    assert_eq!(
        result.score.len(),
        2,
        "a played match has its score, a's then b's"
    );
    assert!(
        matches!(
            to(&over, a).first(),
            Some(ServerMsg::GameOver { rewards: None, .. })
        ),
        "its players hear game_over first, a friendly's: {:?}",
        to(&over, a)
    );
}

#[test]
fn the_final_crowns_a_champion_who_gets_a_trophy_and_everyone_a_place() {
    let mut hub = room_of(4);
    let (id, mut out) = started(&mut hub, 0);
    let mut now = 10;
    let mut view = cup(&out, 1).unwrap();
    while view.status == TournamentStatus::Running {
        let dealt = deal_all(&mut hub, &view, now);
        let live = cup(&dealt, 1).unwrap();
        out = a_wins_all(&mut hub, &live, now + 5);
        view = cup(&out, 1).unwrap();
        now += 100;
    }
    assert_eq!(view.status, TournamentStatus::Finished);
    assert_eq!(view.round, None, "nothing is being played");
    let champion = holder(&view, view.champion.expect("a champion"));
    let places: Vec<u8> = view.standings.iter().map(|s| s.place).collect();
    assert_eq!(
        places,
        vec![1, 2, 3, 3],
        "champion, runner-up, two semi-finalists"
    );
    assert_eq!(holder(&view, view.standings[0].seed), champion);

    let lobby = to(&out, champion)
        .into_iter()
        .find_map(|m| match m {
            ServerMsg::RoomUpdate { seats, kind, .. } => Some((seats, kind)),
            _ => None,
        })
        .expect("the room hears the trophy");
    assert_eq!(lobby.1, Some(RoomKind::Tournament));
    let shown = lobby
        .0
        .iter()
        .filter_map(|s| s.player.as_ref())
        .find(|p| p.public_id == public_id(champion))
        .unwrap();
    assert_eq!(
        shown.tournament_trophies, 1,
        "the champion's trophy shows on their seat"
    );

    let last = records(&out).pop().expect("the end is written down");
    assert_eq!(
        (last.id, last.status, last.champion),
        (id, TournamentStatus::Finished, Some(user(champion)))
    );
    assert!(
        !hub.tournament_running(ROOM),
        "the room is between tournaments again"
    );
    assert_eq!(
        hub.tournament_state(ROOM),
        Some((TournamentStatus::Finished, None)),
        "and still shows the last one"
    );
    let again = charge_of(&room_start(&mut hub, 1, now));
    assert_ne!(again, id, "the next tournament charges its own card");
}

#[test]
fn the_record_is_written_at_the_start_and_after_every_decided_match_ever_newer() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let mut written = records(&out);
    assert_eq!(written.len(), 1, "written at the start");
    assert_eq!(written[0].status, TournamentStatus::Running);
    assert_eq!(written[0].payer, user(1), "with who paid its card");
    assert_eq!(written[0].entrants.len(), 4);
    let view = cup(&out, 1).unwrap();
    let dealt = deal_all(&mut hub, &view, 10);
    let live = cup(&dealt, 1).unwrap();
    let decided = a_wins_all(&mut hub, &live, 20);
    written.extend(records(&decided));
    assert!(
        written.len() >= 3,
        "and again after each result: {}",
        written.len()
    );
    let versions: Vec<u32> = written.iter().map(|r| r.version).collect();
    let mut rising = versions.clone();
    rising.sort_unstable();
    rising.dedup();
    assert_eq!(versions, rising, "every write is newer than the last");
}

#[test]
fn a_tied_board_sends_the_better_seed_through_and_its_ending_names_only_them() {
    // Three: the bye's holder is free to watch the one match of round 1.
    let mut hub = room_of(3);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let dealt = deal_all(&mut hub, &view, 10);
    let live = cup(&dealt, 1).unwrap();
    let m = live.rounds[0]
        .iter()
        .find(|m| m.status == MatchStatus::Playing)
        .unwrap()
        .clone();
    let (a, b) = (m.a.unwrap(), m.b.unwrap());
    let players = [holder(&live, a), holder(&live, b)];
    let watcher = (1..=3).find(|n| !players.contains(n)).unwrap();
    let match_id = m.match_id.clone().unwrap();
    assert!(
        matches!(
            to(&spectate(&mut hub, watcher, &match_id, 15), watcher).first(),
            Some(ServerMsg::SpectateSnapshot { .. })
        ),
        "the bye's holder watches the match"
    );
    let id = Uuid::parse_str(&match_id).unwrap();
    let out = hub.finish(id, vec![0, 1], EndReason::Finished, 20);
    let view = cup(&out, 1).unwrap();
    let result = view.rounds[0]
        .iter()
        .find(|x| x.match_id == m.match_id)
        .and_then(|x| x.result.clone())
        .unwrap();
    let better = a.min(b);
    assert_eq!(
        result.winner,
        Some(better),
        "a knockout needs one winner; seeds are random, so the better seed is a fair coin"
    );
    // Seat 0 is the bracket's a.
    let through = vec![u8::from(better == b)];
    for n in players {
        assert_eq!(
            game_over_of(&out, n).map(|(winners, _)| winners),
            Some(through.clone()),
            "each player's result names the one the bracket sends through, or both would \
             read a win and the app would tell the other they went through"
        );
    }
    let watched = to(&out, watcher).into_iter().find_map(|msg| match msg {
        ServerMsg::Spectated { event, .. } => match *event {
            ServerMsg::GameOver { winners, .. } => Some(winners),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(
        watched,
        Some(through),
        "its watchers hear the same one winner, not a tie that sends nobody through"
    );
}

// ---- leaving --------------------------------------------------------------

#[test]
fn leaving_mid_match_resigns_the_match_and_withdraws_the_player() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let dealt = deal_all(&mut hub, &view, 10);
    let live = cup(&dealt, 1).unwrap();
    let m = live.rounds[0]
        .iter()
        .find(|m| {
            m.status == MatchStatus::Playing
                && holder(&live, m.a.unwrap()) != 1
                && holder(&live, m.b.unwrap()) != 1
        })
        .or_else(|| {
            live.rounds[0]
                .iter()
                .find(|m| m.status == MatchStatus::Playing)
        })
        .unwrap()
        .clone();
    let (a, leaver) = (holder(&live, m.a.unwrap()), holder(&live, m.b.unwrap()));
    let stay: Vec<u128> = (1..=4).filter(|&n| n != leaver).collect();
    let mut snapshot = cup_room(&stay, 8);
    snapshot.host = user(stay[0]);
    let out = hub.sync_room(snapshot, Vec::new(), 20);
    assert_eq!(
        game_over_of(&out, a),
        Some((vec![0], EndReason::Resigned)),
        "the other player wins, by resignation"
    );
    let view = cup(&out, a).unwrap();
    assert!(
        view.entrants[usize::from(m.b.unwrap()) - 1].left,
        "the bracket marks who left"
    );
    assert!(!hub.is_playing(user(leaver)));
    assert!(
        cup(&out, leaver).is_none(),
        "nobody outside the room hears it"
    );
}

fn game_over_of(out: &[Out], n: u128) -> Option<(Vec<u8>, EndReason)> {
    to(out, n).into_iter().find_map(|m| match m {
        ServerMsg::GameOver {
            winners, reason, ..
        } => Some((winners, reason)),
        _ => None,
    })
}

#[test]
fn leaving_at_an_open_gate_is_an_immediate_walkover() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let (match_id, a, b) = gates(&view)
        .into_iter()
        .find(|(_, a, b)| *a != 1 && *b != 1)
        .unwrap();
    let stay: Vec<u128> = (1..=4).filter(|&n| n != b).collect();
    let out = hub.sync_room(cup_room(&stay, 8), Vec::new(), 10);
    let view = cup(&out, a).unwrap();
    let decided = view.rounds[0]
        .iter()
        .find(|m| m.match_id.as_deref() == Some(&match_id))
        .and_then(|m| m.result.clone())
        .expect("decided at once, not at the gate's end");
    assert_eq!(
        (decided.winner.map(|s| holder(&view, s)), decided.how),
        (Some(a), Decided::Walkover)
    );
}

#[test]
fn the_last_member_out_abandons_a_running_tournament() {
    let mut hub = room_of(3);
    started(&mut hub, 0);
    let out = hub.close_room(ROOM, RoomClosed::Emptied);
    let last = records(&out).pop().expect("written down");
    assert_eq!(
        (last.status, last.ended, last.champion),
        (
            TournamentStatus::Abandoned,
            Some(TournamentEnded::EveryoneLeft),
            None
        ),
        "nobody is crowned by an empty room"
    );
}

#[test]
fn a_moderator_closing_the_room_abandons_its_tournament_and_ends_every_watch() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let (match_id, a, b) = gates(&view)[0].clone();
    ready(&mut hub, a, &match_id, 10);
    ready(&mut hub, b, &match_id, 10);
    let watcher = (1..=4).find(|n| *n != a && *n != b).unwrap();
    send(
        &mut hub,
        watcher,
        ClientMsg::Spectate {
            match_id: match_id.clone(),
        },
        20,
    );
    let out = hub.close_room(ROOM, RoomClosed::ByAdmin);
    assert_eq!(
        to(&out, watcher).first(),
        Some(&ServerMsg::SpectateEnd {
            match_id: match_id.clone(),
            reason: SpectateEndReason::Left
        }),
        "the watcher is told the watch is over first: {:?}",
        to(&out, watcher)
    );
    let view = cup(&out, watcher).expect("then sees it abandoned");
    assert_eq!(
        (view.status, view.ended),
        (TournamentStatus::Abandoned, Some(TournamentEnded::Closed))
    );
    assert!(
        view.rounds
            .iter()
            .flatten()
            .all(|m| m.status != MatchStatus::ReadyCheck && m.status != MatchStatus::Playing),
        "an abandoned bracket has nothing open or live"
    );
    assert!(
        errors(&out, watcher).contains(&"room_closed".to_owned()),
        "and then that the room closed"
    );
}

#[test]
fn an_entrant_still_in_cannot_queue_but_one_knocked_out_can() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let dealt = deal_all(&mut hub, &view, 10);
    let live = cup(&dealt, 1).unwrap();
    let m = live.rounds[0]
        .iter()
        .find(|m| m.status == MatchStatus::Playing)
        .unwrap()
        .clone();
    let (winner, loser) = (holder(&live, m.a.unwrap()), holder(&live, m.b.unwrap()));
    send(&mut hub, loser, ClientMsg::Resign, 20);
    let queue = ClientMsg::QueueJoin {
        mode: Mode::Freestyle,
        players: 2,
    };
    assert_eq!(
        errors(&send(&mut hub, winner, queue.clone(), 30), winner),
        vec!["already_playing"],
        "they could not answer their next gate from a quick match"
    );
    assert!(
        errors(&send(&mut hub, loser, queue, 30), loser).is_empty(),
        "a player who is out may queue"
    );
}

#[test]
fn a_room_with_a_tournament_running_is_never_expired_between_rounds() {
    let mut hub = room_of(3);
    started(&mut hub, 0);
    assert_eq!(
        hub.rooms_in_play(),
        vec![ROOM],
        "no match is live at a gate, but the room is in use"
    );
}

// ---- spectating -------------------------------------------------------------

/// A 4-player room with one match dealt; returns the hub, the match id, its
/// two players and the two who are not playing.
fn one_live_match() -> (CarromHub, String, (u128, u128), (u128, u128)) {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let (match_id, a, b) = gates(&view)[0].clone();
    ready(&mut hub, a, &match_id, 10);
    ready(&mut hub, b, &match_id, 10);
    let mut idle = (1..=4).filter(|n| *n != a && *n != b);
    let others = (idle.next().unwrap(), idle.next().unwrap());
    (hub, match_id, (a, b), others)
}

fn spectate(hub: &mut CarromHub, n: u128, match_id: &str, now: u64) -> Vec<Out> {
    send(
        hub,
        n,
        ClientMsg::Spectate {
            match_id: match_id.to_owned(),
        },
        now,
    )
}

#[test]
fn a_watcher_gets_the_table_then_every_event_of_it_as_its_players_do() {
    let (mut hub, match_id, (a, b), (w, _)) = one_live_match();
    let out = spectate(&mut hub, w, &match_id, 20);
    let Some(ServerMsg::SpectateSnapshot {
        match_id: watched,
        players,
        state,
        rules,
        ..
    }) = to(&out, w).into_iter().next()
    else {
        panic!("a snapshot first: {out:?}");
    };
    assert_eq!(watched, match_id);
    assert_eq!(players.len(), 2, "names and scores of both");
    assert_eq!(state.shot_number, 0);
    assert_eq!(rules, carrom_core::params::RULES_VERSION);

    let shot = send(
        &mut hub,
        a,
        ClientMsg::Shoot {
            turn: 0,
            shot: BREAK,
        },
        30,
    );
    let theirs: Vec<ServerMsg> = to(&shot, b);
    let watched: Vec<ServerMsg> = to(&shot, w)
        .into_iter()
        .filter_map(|m| match m {
            ServerMsg::Spectated {
                match_id: id,
                event,
            } if id == match_id => Some(*event),
            ServerMsg::TournamentUpdate { .. } => None,
            other => panic!("only spectated frames: {other:?}"),
        })
        .collect();
    assert_eq!(
        watched, theirs,
        "the same events, in the same order, as its players get"
    );

    let over = send(&mut hub, b, ClientMsg::Resign, 40);
    let tail: Vec<ServerMsg> = to(&over, w)
        .into_iter()
        .filter(|m| !matches!(m, ServerMsg::TournamentUpdate { .. }))
        .collect();
    assert!(
        matches!(&tail[..], [
            ServerMsg::Spectated { event, .. },
            ServerMsg::SpectateEnd { reason: SpectateEndReason::Over, .. },
        ] if matches!(**event, ServerMsg::GameOver { rewards: None, .. })),
        "game_over, with no rewards, then the end of the watch: {tail:?}"
    );
}

#[test]
fn watchers_cannot_act_and_players_see_how_many_watch() {
    let (mut hub, match_id, (a, _), (w1, w2)) = one_live_match();
    let watchers = |out: &[Out]| {
        cup(out, a).and_then(|v| {
            v.rounds
                .iter()
                .flatten()
                .find(|m| m.match_id.as_deref() == Some(&match_id))
                .map(|m| m.watchers)
        })
    };
    assert_eq!(watchers(&spectate(&mut hub, w1, &match_id, 20)), Some(1));
    assert_eq!(watchers(&spectate(&mut hub, w2, &match_id, 21)), Some(2));
    let shoot = send(
        &mut hub,
        w1,
        ClientMsg::Shoot {
            turn: 0,
            shot: BREAK,
        },
        22,
    );
    assert!(
        matches!(to(&shoot, w1).as_slice(), [ServerMsg::Error { code, .. }] if code == "not_playing"),
        "a watcher's shot reaches no match: {shoot:?}"
    );
    assert!(send(&mut hub, w1, ClientMsg::Resign, 23).is_empty());
    assert!(send(&mut hub, w1, ClientMsg::Emote { id: 1 }, 23).is_empty());
    assert_eq!(
        watchers(&send(&mut hub, w2, ClientMsg::SpectateStop, 24)),
        Some(1)
    );
    assert_eq!(
        watchers(&hub.disconnect(user(w1), w1 as ConnId, 25)),
        Some(0),
        "a watch belongs to its socket"
    );
}

#[test]
fn only_a_member_not_playing_can_watch_a_live_match_of_their_own_tournament() {
    let (mut hub, match_id, (a, _), (w, _)) = one_live_match();
    assert_eq!(
        errors(&spectate(&mut hub, a, &match_id, 20), a),
        vec!["cannot_spectate"],
        "a player in a match of their own"
    );
    featured(&mut hub, 9, 20);
    assert_eq!(
        errors(&spectate(&mut hub, 9, &match_id, 20), 9),
        vec!["cannot_spectate"],
        "not a member"
    );
    assert_eq!(
        errors(&spectate(&mut hub, w, &Uuid::new_v4().to_string(), 20), w),
        vec!["cannot_spectate"],
        "not a live match of this tournament"
    );
    older_app(&mut hub, w, 21);
    assert_eq!(
        errors(&spectate(&mut hub, w, &match_id, 22), w),
        vec!["cannot_spectate"],
        "an app without the screens"
    );
}

#[test]
fn a_watcher_whose_own_match_is_dealt_is_told_before_match_found() {
    let mut hub = room_of(4);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let all = gates(&view);
    let (first, a, b) = all[0].clone();
    let (second, c, d) = all[1].clone();
    ready(&mut hub, a, &first, 10);
    ready(&mut hub, b, &first, 10);
    spectate(&mut hub, c, &first, 20);
    ready(&mut hub, c, &second, 30);
    let dealt = ready(&mut hub, d, &second, 31);
    let seen: Vec<ServerMsg> = to(&dealt, c);
    let end = seen
        .iter()
        .position(|m| {
            matches!(
                m,
                ServerMsg::SpectateEnd {
                    reason: SpectateEndReason::YourMatch,
                    ..
                }
            )
        })
        .expect("the watch ends");
    let found = seen
        .iter()
        .position(|m| matches!(m, ServerMsg::MatchFound { .. }))
        .expect("their match is dealt");
    assert!(
        end < found,
        "spectate_end{{your_match}} comes before match_found: {seen:?}"
    );
}

#[test]
fn switching_watches_needs_no_spectate_end_and_a_reconnect_forgets_the_watch() {
    let mut hub = room_of(6);
    let (_, out) = started(&mut hub, 0);
    let view = cup(&out, 1).unwrap();
    let all = gates(&view);
    for (match_id, a, b) in &all[..2] {
        ready(&mut hub, *a, match_id, 10);
        ready(&mut hub, *b, match_id, 10);
    }
    let busy: Vec<u128> = all[..2].iter().flat_map(|(_, a, b)| [*a, *b]).collect();
    let w = (1..=6).find(|n| !busy.contains(n)).unwrap();
    spectate(&mut hub, w, &all[0].0, 20);
    let switched = spectate(&mut hub, w, &all[1].0, 21);
    assert!(
        !to(&switched, w)
            .iter()
            .any(|m| matches!(m, ServerMsg::SpectateEnd { .. })),
        "switching sends no spectate_end for the old match"
    );
    let back = featured(&mut hub, w, 30);
    let view = cup(&back, w).unwrap();
    assert!(
        view.rounds.iter().flatten().all(|m| m.watchers == 0),
        "a new socket watches nothing until it asks"
    );
}

// ---- older apps -------------------------------------------------------------

#[test]
fn an_older_app_in_a_tournament_room_is_told_to_update_and_sent_nothing_of_it() {
    let mut hub = room_of(3);
    let out = older_app(&mut hub, 2, 10);
    assert_eq!(
        to(&out, 2),
        vec![super::tournament::needs_update_in_room()],
        "only why it hears nothing: no room_update and no tournament_update"
    );
    let (_, started_out) = started(&mut hub, 20);
    assert!(
        to(&started_out, 2).is_empty(),
        "tournament messages go only to sockets that named the feature"
    );
    let asked = send(&mut hub, 2, ClientMsg::StateRequest, 30);
    assert_eq!(errors(&asked, 2), vec!["room_needs_update"]);
}

#[test]
fn connecting_hears_the_match_then_the_room_then_the_tournament() {
    let (mut hub, _, (a, _), _) = one_live_match();
    let back = featured(&mut hub, a, 100);
    let mine: Vec<&'static str> = to(&back, a)
        .iter()
        .map(|m| match m {
            ServerMsg::StateResume { .. } => "state_resume",
            ServerMsg::RoomUpdate { .. } => "room_update",
            ServerMsg::TournamentUpdate { .. } => "tournament_update",
            _ => "other",
        })
        .collect();
    assert_eq!(
        mine,
        vec!["state_resume", "room_update", "tournament_update"],
        "api.md, Ordering: connecting"
    );
}

#[test]
fn a_tournament_rooms_lobby_has_its_kind_and_no_scoreboard() {
    let mut hub = room_of(3);
    let out = hub.sync_room(cup_room(&[1, 2, 3], 8), Vec::new(), 10);
    let Some(ServerMsg::RoomUpdate {
        kind,
        seats,
        scoreboard,
        ..
    }) = to(&out, 1)
        .into_iter()
        .find(|m| matches!(m, ServerMsg::RoomUpdate { .. }))
    else {
        panic!("{out:?}")
    };
    assert_eq!(kind, Some(RoomKind::Tournament));
    assert_eq!(seats.len(), 8, "one slot per place");
    assert!(scoreboard.is_empty(), "its tally is the bracket");
}

#[test]
fn a_lobby_rebuilt_after_a_restart_shows_the_tournament_the_database_has() {
    let mut before = room_of(3);
    let (_, out) = started(&mut before, 0);
    let mut kept = cup(&out, 1).unwrap();
    abandoned_view(&mut kept, TournamentEnded::ServerRestart);

    let mut after = CarromHub::default();
    after.sync_room_with(cup_room(&[1, 2, 3], 8), Vec::new(), Some(kept.clone()), 0);
    let back = featured(&mut after, 2, 10);
    assert_eq!(
        cup(&back, 2),
        Some(kept),
        "a member reconnecting finds the room as the database has it"
    );
    assert!(!after.tournament_running(ROOM), "and can start a new one");
}
