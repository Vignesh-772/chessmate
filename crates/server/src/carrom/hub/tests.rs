//! Every rule the carrom hub enforces, by name, with time as a plain number.

use carrom_core::ShotInput;
use carrom_core::wire::{ClientMsg, EndReason, ServerMsg, close_code};
use carrom_core::{GameConfig, GameState, Mode, state_hash};
use uuid::Uuid;

use super::*;
use crate::carrom::versions::Rules;

/// Straight up the middle at full power: legal from the opening and certain
/// to touch the pack.
const BREAK: ShotInput = ShotInput {
    place: 0,
    dir_x: 0,
    dir_y: 1000,
    power: 1000,
};

fn user(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn profile(n: u128) -> Profile {
    Profile {
        public_id: format!("P{n:05}"),
        name: format!("Player {n}"),
        striker_skin: None,
        tournament_trophies: 0,
    }
}

/// User `n` connected on connection `n`, from an app on the newest rules.
fn online(hub: &mut CarromHub, n: u128, now: u64) -> Vec<Out> {
    online_on(hub, n, Rules::NEWEST, now)
}

/// User `n` connected on connection `n`, from an app on `rules`.
fn online_on(hub: &mut CarromHub, n: u128, rules: Rules, now: u64) -> Vec<Out> {
    hub.connect(
        user(n),
        n as ConnId,
        profile(n),
        rules,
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

fn queue(mode: Mode, players: u8) -> ClientMsg {
    ClientMsg::QueueJoin { mode, players }
}

fn shoot(turn: u32) -> ClientMsg {
    ClientMsg::Shoot { turn, shot: BREAK }
}

/// Users 1..=n online and matched in `mode`; returns the match id.
fn matched(hub: &mut CarromHub, mode: Mode, n: u8, now: u64) -> String {
    let mut last = Vec::new();
    for i in 1..=u128::from(n) {
        online(hub, i, now);
        last = send(hub, i, queue(mode, n), now);
    }
    to(&last, 1)
        .into_iter()
        .find_map(|m| match m {
            ServerMsg::MatchFound { match_id, .. } => Some(match_id),
            _ => None,
        })
        .expect("the last player to queue completes the table")
}

fn game_over(out: &[Out], n: u128) -> Option<(Vec<u8>, EndReason)> {
    to(out, n).into_iter().find_map(|m| match m {
        ServerMsg::GameOver {
            winners, reason, ..
        } => Some((winners, reason)),
        _ => None,
    })
}

fn has_turn(out: &[Out], n: u128) -> Option<(u32, u8, u64)> {
    to(out, n).into_iter().find_map(|m| match m {
        ServerMsg::Turn {
            turn,
            player,
            remaining_ms,
        } => Some((turn, player, remaining_ms)),
        _ => None,
    })
}

// ---- queue --------------------------------------------------------------

#[test]
fn quick_match_pairs_two_players_queued_for_the_same_mode_and_size() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    assert!(
        send(&mut hub, 1, queue(Mode::Freestyle, 2), 0).is_empty(),
        "alone, nobody is matched"
    );
    let out = send(&mut hub, 2, queue(Mode::Freestyle, 2), 5);
    for (n, seat) in [(1, 0), (2, 1)] {
        let found = to(&out, n).into_iter().find_map(|m| match m {
            ServerMsg::MatchFound {
                you,
                players,
                room_code,
                ..
            } => Some((you, players, room_code)),
            _ => None,
        });
        let (you, players, room_code) =
            found.unwrap_or_else(|| panic!("player {n} is told of the match"));
        assert_eq!(
            you, seat,
            "whoever queued first is seated first and shoots first"
        );
        assert_eq!(players.len(), 2, "both players are introduced");
        assert_eq!(room_code, None, "a quick match has no room code");
    }
    assert!(hub.is_playing(user(1)) && hub.is_playing(user(2)));
}

#[test]
fn different_modes_or_table_sizes_never_share_a_queue() {
    let mut hub = CarromHub::default();
    for n in 1..=3 {
        online(&mut hub, n, 0);
    }
    send(&mut hub, 1, queue(Mode::Freestyle, 2), 0);
    let classic = send(&mut hub, 2, queue(Mode::Classic, 2), 0);
    let four = send(&mut hub, 3, queue(Mode::Freestyle, 4), 0);
    assert!(
        classic.is_empty() && four.is_empty(),
        "a Freestyle 2 player must not be dealt into Classic or a four-player table"
    );
    assert!(!hub.is_playing(user(1)));
}

#[test]
fn a_four_player_table_waits_for_four() {
    let mut hub = CarromHub::default();
    for n in 1..=3 {
        online(&mut hub, n, 0);
        let out = send(&mut hub, n, queue(Mode::Classic, 4), 0);
        assert!(out.is_empty(), "{n} of 4 is not a table");
    }
    online(&mut hub, 4, 0);
    let out = send(&mut hub, 4, queue(Mode::Classic, 4), 0);
    for n in 1..=4 {
        assert!(
            to(&out, n)
                .iter()
                .any(|m| matches!(m, ServerMsg::MatchFound { .. })),
            "all four are dealt in once the fourth arrives"
        );
    }
}

#[test]
fn a_lonely_queue_is_offered_a_bot_after_thirty_seconds_and_only_once() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    send(&mut hub, 1, queue(Mode::Freestyle, 2), 1_000);
    assert!(
        to(&hub.tick(30_999), 1).is_empty(),
        "29.999 s is not yet 30"
    );
    let offered = hub.tick(31_000);
    assert_eq!(
        to(&offered, 1),
        vec![ServerMsg::OfferBotGame],
        "after 30 s alone the player is offered a bot rather than a spinner"
    );
    assert!(
        to(&hub.tick(90_000), 1).is_empty(),
        "the offer is made once, not every tick"
    );
}

#[test]
fn leaving_the_queue_means_never_being_matched_from_it() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    send(&mut hub, 1, queue(Mode::Freestyle, 2), 0);
    send(&mut hub, 1, ClientMsg::QueueLeave, 1);
    assert!(
        send(&mut hub, 2, queue(Mode::Freestyle, 2), 2).is_empty(),
        "the queue is empty again"
    );
    assert!(!hub.is_playing(user(1)));
}

#[test]
fn quick_match_queues_two_or_four_and_three_play_only_in_rooms() {
    for (rules, mode) in [
        (Rules::V1, Mode::Freestyle),
        (Rules::V2, Mode::Freestyle),
        (Rules::V2, Mode::Classic),
    ] {
        let mut hub = CarromHub::default();
        online_on(&mut hub, 1, rules, 0);
        let out = send(&mut hub, 1, queue(mode, 3), 0);
        assert!(
            matches!(to(&out, 1).as_slice(), [ServerMsg::Error { code, .. }] if code == "bad_players"),
            "{rules:?} {mode:?}: no three-player queue yet (owner, 21 October 2026), and rules 1 \
             would panic on 3: {out:?}"
        );
    }
}

#[test]
fn a_player_in_a_match_cannot_queue_for_another() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = send(&mut hub, 1, queue(Mode::Classic, 2), 10);
    assert!(
        matches!(to(&out, 1).as_slice(), [ServerMsg::Error { code, .. }] if code == "already_playing"),
        "one game at a time: {out:?}"
    );
}

// ---- turns --------------------------------------------------------------

#[test]
fn every_turn_message_carries_the_time_remaining() {
    let mut hub = CarromHub::default();
    let mut out = Vec::new();
    for n in 1..=2 {
        online(&mut hub, n, 0);
        out = send(&mut hub, n, queue(Mode::Freestyle, 2), 1_000);
    }
    assert_eq!(
        has_turn(&out, 2),
        Some((0, 0, 23_000)),
        "the first turn is announced with the full 20 s plus the 3 s start countdown, relative so client clock skew does not matter"
    );
    let resumed = send(&mut hub, 2, ClientMsg::StateRequest, 6_000);
    let remaining = to(&resumed, 2).into_iter().find_map(|m| match m {
        ServerMsg::StateResume { remaining_ms, .. } => Some(remaining_ms),
        _ => None,
    });
    assert_eq!(
        remaining,
        Some(18_000),
        "five seconds later, eighteen remain"
    );
}

#[test]
fn a_shot_from_the_player_to_move_is_applied_and_broadcast_with_its_state_hash() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = send(&mut hub, 1, shoot(0), 100);

    let mut replay = GameState::new(GameConfig::new(Mode::Freestyle, 2));
    carrom_core::apply_shot(&mut replay, &BREAK, |_, _| {}).unwrap();

    for n in 1..=2 {
        let result = to(&out, n).into_iter().find_map(|m| match m {
            ServerMsg::ShotResult {
                turn,
                player,
                state,
                hash,
                ..
            } => Some((turn, player, state, hash)),
            _ => None,
        });
        let (turn, player, state, hash) =
            result.unwrap_or_else(|| panic!("player {n} sees the shot"));
        assert_eq!((turn, player), (0, 0));
        assert_eq!(
            state, replay,
            "the server's state is what the rules produce"
        );
        assert_eq!(
            hash,
            state_hash(&replay),
            "the hash lets a client prove its own replay matched the server's"
        );
    }
    assert!(
        has_turn(&out, 2).is_some(),
        "the next turn is announced after the result"
    );
}

#[test]
fn a_shot_out_of_turn_is_rejected_and_changes_nothing() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = send(&mut hub, 2, shoot(0), 100);
    assert_eq!(
        to(&out, 2),
        vec![ServerMsg::ShotRejected {
            turn: 0,
            reason: "not_your_turn".to_owned()
        }],
        "player 1 moves first"
    );
    assert!(
        to(&out, 1).is_empty(),
        "the player on turn hears nothing of it"
    );
    let first = send(&mut hub, 1, shoot(0), 200);
    assert!(
        to(&first, 1)
            .iter()
            .any(|m| matches!(m, ServerMsg::ShotResult { .. })),
        "the rejected attempt did not consume turn 0"
    );
}

#[test]
fn a_duplicate_shoot_for_a_played_turn_gets_the_stored_result_again() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let first = send(&mut hub, 1, shoot(0), 100);
    let original = to(&first, 1)
        .into_iter()
        .find(|m| matches!(m, ServerMsg::ShotResult { .. }))
        .unwrap();

    // The client lost the reply and sends the same shot again.
    let again = send(&mut hub, 1, shoot(0), 3_000);
    assert_eq!(
        to(&again, 1),
        vec![original],
        "a retry is answered from the record, so a flaky connection can never shoot twice"
    );
    assert!(
        to(&again, 2).is_empty(),
        "the opponent is not shown the shot a second time"
    );
}

#[test]
fn a_shot_the_rules_refuse_is_rejected_with_the_rules_reason_and_the_clock_runs_on() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let weak = ClientMsg::Shoot {
        turn: 0,
        shot: ShotInput { power: 0, ..BREAK },
    };
    let out = send(&mut hub, 1, weak, 1_000);
    assert_eq!(
        to(&out, 1),
        vec![ServerMsg::ShotRejected {
            turn: 0,
            reason: "bad_power".to_owned()
        }],
        "the reason is carrom-core's own code"
    );
    assert!(
        has_turn(&out, 1).is_none(),
        "a refused shot does not restart the clock"
    );
    let skipped = hub.tick(23_000);
    assert!(
        to(&skipped, 1)
            .iter()
            .any(|m| matches!(m, ServerMsg::TurnSkipped { .. })),
        "the original 20 s still runs out on time"
    );
}

#[test]
fn a_shot_for_a_future_turn_is_rejected() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = send(&mut hub, 1, shoot(5), 100);
    assert_eq!(
        to(&out, 1),
        vec![ServerMsg::ShotRejected {
            turn: 5,
            reason: "not_yet".to_owned()
        }]
    );
}

#[test]
fn the_next_turn_is_credited_the_shots_animation_time() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = send(&mut hub, 1, shoot(0), 1_000);
    let steps = to(&out, 2)
        .into_iter()
        .find_map(|m| match m {
            ServerMsg::ShotResult { outcome, .. } => Some(u64::from(outcome.steps)),
            _ => None,
        })
        .unwrap();
    let (_, _, remaining) = has_turn(&out, 2).unwrap();
    assert_eq!(
        remaining,
        20_000 + steps.min(10_000),
        "watching the shot play out must not come out of the next player's 20 s"
    );
}

#[test]
fn a_turn_that_runs_out_is_skipped_and_broadcast() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    assert!(
        hub.tick(22_999).is_empty(),
        "not before the 3 s countdown and the 20 s are up"
    );
    let out = hub.tick(23_000);
    let mut expected = GameState::new(GameConfig::new(Mode::Freestyle, 2));
    expected.skip_turn();
    for n in 1..=2 {
        assert!(
            to(&out, n).contains(&ServerMsg::TurnSkipped {
                turn: 0,
                player: 0,
                hash: state_hash(&expected),
                state: expected.clone(),
            }),
            "player {n} is told turn 0 was skipped, with the state skip_turn left"
        );
    }
    assert_eq!(
        has_turn(&out, 1),
        Some((1, 1, 20_000)),
        "and the other player gets a fresh 20 s"
    );
}

#[test]
fn three_consecutive_timeouts_forfeit() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    // Nobody shoots. Seat 0 times out at 23, 63 and 103 s (the first turn has the
    // 3 s countdown on top); seat 1 at 43 and 83.
    for now in [23_000, 43_000, 63_000, 83_000] {
        let out = hub.tick(now);
        assert!(
            game_over(&out, 1).is_none(),
            "at {now} ms nobody has three in a row yet"
        );
    }
    let out = hub.tick(103_000);
    assert_eq!(
        game_over(&out, 2),
        Some((vec![1], EndReason::TimedOut)),
        "seat 0's third consecutive timeout forfeits the game"
    );
}

#[test]
fn a_shot_resets_the_consecutive_timeout_count() {
    let mut hub = CarromHub::default();
    let match_id = Uuid::parse_str(&matched(&mut hub, Mode::Freestyle, 2, 0)).unwrap();
    for now in [23_000, 43_000, 63_000, 83_000] {
        hub.tick(now);
    }
    let timeouts = |hub: &CarromHub| -> Vec<u8> {
        hub.matches[&match_id]
            .seats
            .iter()
            .map(|s| s.consecutive_timeouts)
            .collect()
    };
    assert_eq!(timeouts(&hub), vec![2, 2], "two timeouts each");
    let played = send(&mut hub, 1, shoot(4), 83_001);
    assert!(
        to(&played, 1)
            .iter()
            .any(|m| matches!(m, ServerMsg::ShotResult { .. }))
    );
    assert_eq!(
        timeouts(&hub),
        vec![0, 2],
        "a shot proves the player is there, so only consecutive timeouts count"
    );
}

// ---- disconnects --------------------------------------------------------

#[test]
fn a_disconnected_player_is_announced_with_sixty_seconds_grace() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = hub.disconnect(user(2), 2, 1_000);
    assert_eq!(
        to(&out, 1),
        vec![ServerMsg::PlayerDisconnected {
            player: 1,
            grace_seconds: 60
        }]
    );
}

#[test]
fn a_player_back_inside_the_grace_gets_state_resume_first_and_play_goes_on() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    hub.disconnect(user(2), 2, 1_000);
    let back = hub.connect(
        user(2),
        22,
        profile(2),
        Rules::NEWEST,
        Features::default(),
        50_000,
    );
    let first = to(&back, 2).into_iter().next();
    assert!(
        matches!(first, Some(ServerMsg::StateResume { you: 1, .. })),
        "state_resume comes before anything else, so the board can be drawn: {first:?}"
    );
    assert_eq!(
        to(&back, 1),
        vec![ServerMsg::PlayerReconnected { player: 1 }],
        "the opponent stops waiting"
    );
    let out = hub.tick(61_001);
    assert!(
        game_over(&out, 1).is_none(),
        "a player who came back inside the grace is not forfeited when it would have run out"
    );
}

#[test]
fn a_player_gone_past_the_grace_forfeits() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    // Seat 0 keeps shooting so the turn clock cannot end things first.
    hub.disconnect(user(2), 2, 0);
    assert!(
        game_over(&hub.tick(59_999), 1).is_none(),
        "59.999 s is inside the grace"
    );
    let out = hub.tick(60_000);
    assert_eq!(
        game_over(&out, 1),
        Some((vec![0], EndReason::Abandoned)),
        "sixty seconds away forfeits"
    );
}

#[test]
fn in_a_four_player_game_the_others_continue_while_two_remain() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 4, 0);
    let out = send(&mut hub, 4, ClientMsg::Resign, 100);
    assert!(game_over(&out, 1).is_none(), "three left: play on");
    assert!(
        to(&out, 1).contains(&ServerMsg::PlayerDisconnected {
            player: 3,
            grace_seconds: 0
        }),
        "the others learn seat 3 has gone for good"
    );
    let out = send(&mut hub, 3, ClientMsg::Resign, 200);
    assert!(game_over(&out, 1).is_none(), "two left: still a game");
    let out = send(&mut hub, 2, ClientMsg::Resign, 300);
    assert_eq!(
        game_over(&out, 1),
        Some((vec![0], EndReason::Resigned)),
        "one left: the last player standing wins"
    );
}

#[test]
fn a_forfeited_seat_is_skipped_when_its_turn_comes() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 4, 0);
    send(&mut hub, 2, ClientMsg::Resign, 10);
    // Seat 0 lets its turn run out; seat 1 is next in line but has resigned.
    let out = hub.tick(23_000);
    assert!(
        to(&out, 3).iter().any(|m| matches!(
            m,
            ServerMsg::TurnSkipped {
                player: 1,
                turn: 1,
                ..
            }
        )),
        "seat 1's turn is skipped and broadcast, so every client's state stays in step"
    );
    assert_eq!(
        has_turn(&out, 3),
        Some((2, 2, 20_000)),
        "play passes straight to seat 2, with a full clock"
    );
}

#[test]
fn a_four_player_classic_game_ends_when_one_team_is_left() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Classic, 4, 0);
    // Seats 1 and 3 are black. With both gone, white has nobody to play.
    let out = send(&mut hub, 2, ClientMsg::Resign, 10);
    assert!(game_over(&out, 1).is_none(), "black still has seat 3");
    let out = send(&mut hub, 4, ClientMsg::Resign, 20);
    assert_eq!(
        game_over(&out, 1),
        Some((vec![0, 2], EndReason::Resigned)),
        "partners share the win when the other team has left"
    );
}

#[test]
fn resigning_a_two_player_game_hands_it_to_the_opponent() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = send(&mut hub, 1, ClientMsg::Resign, 10);
    for n in 1..=2 {
        assert_eq!(
            game_over(&out, n),
            Some((vec![1], EndReason::Resigned)),
            "player {n} hears the result, the resigner included"
        );
    }
    assert!(
        !hub.is_playing(user(1)) && !hub.is_playing(user(2)),
        "both are free to play again"
    );
}

#[test]
fn a_finished_match_is_recorded_once_with_its_winners() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    send(&mut hub, 2, ClientMsg::Resign, 10);
    let finished = hub.take_finished();
    assert_eq!(finished.len(), 1);
    assert_eq!(
        finished[0].winners,
        vec![user(1)],
        "winners are accounts, for paying out"
    );
    assert_eq!(finished[0].players, vec![user(1), user(2)]);
    assert_eq!(finished[0].reason, EndReason::Resigned);
    assert!(
        hub.take_finished().is_empty(),
        "drained: a match is paid exactly once"
    );
}

#[test]
fn a_finished_match_counts_each_seats_own_strikes_and_coins() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = send(&mut hub, 1, shoot(0), 10);
    let outcome = to(&out, 1)
        .into_iter()
        .find_map(|m| match m {
            ServerMsg::ShotResult { outcome, .. } => Some(outcome),
            _ => None,
        })
        .expect("the break is played");
    send(&mut hub, 2, ClientMsg::Resign, 20);
    let finished = hub.take_finished();
    let kept = if outcome.foul {
        0
    } else {
        outcome
            .pocketed
            .iter()
            .filter(|&&id| (1..=18).contains(&id) && !outcome.returned.contains(&id))
            .count() as u32
    };
    assert_eq!(
        finished[0].stats,
        vec![
            SeatStats {
                shots: 1,
                own_pieces: kept,
                queens: 0,
                multi_pots: u32::from(kept >= 2),
                fouls: u32::from(outcome.foul),
                left: false,
            },
            SeatStats {
                left: true,
                ..SeatStats::default()
            },
        ],
        "XP is paid on the server's own count of each seat's strikes"
    );
    assert_eq!(
        finished[0].sides,
        vec![0, 1],
        "in Freestyle every seat plays for itself"
    );
}

#[test]
fn a_seat_that_forfeits_is_marked_as_having_left_and_the_winner_is_not() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 4, 0);
    for (n, now) in [(2, 10), (3, 20), (4, 30)] {
        send(&mut hub, n, ClientMsg::Resign, now);
    }
    let finished = hub.take_finished();
    assert_eq!(finished[0].winners, vec![user(1)]);
    let left: Vec<bool> = finished[0].stats.iter().map(|s| s.left).collect();
    assert_eq!(
        left,
        vec![false, true, true, true],
        "leaving is what makes a short loss a quit, so each seat's departure is recorded"
    );
}

#[test]
fn partners_in_classic_share_a_side() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Classic, 4, 0);
    for n in 1..=4 {
        send(&mut hub, n, ClientMsg::Resign, 10);
    }
    let finished = hub.take_finished();
    assert_eq!(
        finished[0].sides,
        vec![0, 1, 0, 1],
        "seats 0 and 2 play white together, so they are never rated against each other"
    );
}

// ---- relays -------------------------------------------------------------

fn aim(turn: u32) -> ClientMsg {
    ClientMsg::Aim {
        turn,
        place: 0,
        dir_x: 0,
        dir_y: 1000,
        power: 500,
    }
}

#[test]
fn aim_is_relayed_to_the_others_at_most_ten_a_second() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let relayed: usize = (0..15)
        .map(|i| to(&send(&mut hub, 1, aim(0), 100 + i), 2).len())
        .sum();
    assert_eq!(
        relayed, 10,
        "a client flooding aim frames gets ten a second through"
    );
    assert_eq!(
        to(&send(&mut hub, 1, aim(0), 1_100), 2),
        vec![ServerMsg::OpponentAim {
            player: 0,
            place: 0,
            dir_x: 0,
            dir_y: 1000,
            power: 500
        }],
        "the next second has a fresh allowance"
    );
}

#[test]
fn aim_from_a_player_not_on_turn_is_dropped() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    assert!(
        send(&mut hub, 2, aim(0), 100).is_empty(),
        "only the shooter's aim is worth showing"
    );
    assert!(
        send(&mut hub, 1, aim(7), 100).is_empty(),
        "a stale turn's aim is dropped"
    );
}

#[test]
fn an_emote_is_relayed_to_the_others() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = send(&mut hub, 2, ClientMsg::Emote { id: 7 }, 100);
    assert_eq!(to(&out, 1), vec![ServerMsg::Emote { player: 1, id: 7 }]);
    assert!(to(&out, 2).is_empty(), "not echoed to the sender");
}

// ---- connections --------------------------------------------------------

#[test]
fn a_second_connection_closes_the_first_with_4005() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    let out = hub.connect(
        user(1),
        99,
        profile(1),
        Rules::NEWEST,
        Features::default(),
        10,
    );
    assert!(
        out.contains(&Out::Close {
            conn: 1,
            code: close_code::REPLACED,
            reason: "replaced"
        }),
        "one account, one socket: the old one is told why it was closed"
    );
    assert_eq!(
        hub.conn_of(user(1)),
        Some(99),
        "the new connection is the player now"
    );
}

#[test]
fn a_replaced_connection_closing_does_not_disconnect_the_player() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    hub.connect(
        user(2),
        22,
        profile(2),
        Rules::NEWEST,
        Features::default(),
        100,
    );
    // The old socket's teardown arrives after the new one connected.
    let out = hub.disconnect(user(2), 2, 200);
    assert!(
        out.is_empty(),
        "the stale close must not announce a disconnect: {out:?}"
    );
    assert_eq!(
        hub.conn_of(user(2)),
        Some(22),
        "and must not unregister the new socket"
    );
    assert!(
        game_over(&hub.tick(60_000), 1).is_none(),
        "nor start a grace that forfeits a player who never left"
    );
}

#[test]
fn messages_from_a_replaced_connection_are_ignored() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    hub.connect(
        user(1),
        11,
        profile(1),
        Rules::NEWEST,
        Features::default(),
        100,
    );
    assert!(
        hub.handle(user(1), 1, shoot(0), 150).is_empty(),
        "the old socket no longer speaks for the player"
    );
}

#[test]
fn state_request_resends_the_game_state() {
    let mut hub = CarromHub::default();
    let match_id = matched(&mut hub, Mode::Freestyle, 2, 0);
    let out = send(&mut hub, 1, ClientMsg::StateRequest, 10);
    assert!(
        matches!(to(&out, 1).as_slice(), [ServerMsg::StateResume { match_id: m, you: 0, .. }] if *m == match_id),
        "{out:?}"
    );
}

// ---- rooms --------------------------------------------------------------

const ROOM: Uuid = Uuid::from_u128(0xA11CE);

fn room(members: &[u128], seats: u8) -> RoomSnapshot {
    RoomSnapshot {
        id: ROOM,
        code: "K7PQ2".to_owned(),
        host: user(1),
        seats,
        mode: Mode::Freestyle,
        members: members.iter().map(|&n| user(n)).collect(),
        rules: Rules::NEWEST,
        kind: RoomKind::Friendly,
    }
}

fn start(hub: &mut CarromHub, n: u128, now: u64) -> Vec<Out> {
    send(
        hub,
        n,
        ClientMsg::RoomStart {
            room_id: ROOM.to_string(),
            mode: None,
        },
        now,
    )
}

/// The match a room start asked a card for.
fn charge_of(out: &[Out]) -> Uuid {
    match out {
        [Out::Effect(Effect::ChargeRoomCard { match_id, .. })] => *match_id,
        _ => panic!("a start that passed its checks asks for one card and nothing else: {out:?}"),
    }
}

/// Starts the room as user 1 and answers the card charge with `result`.
fn start_charged(hub: &mut CarromHub, result: ChargeResult, now: u64) -> (Uuid, Vec<Out>) {
    let match_id = charge_of(&start(hub, 1, now));
    (match_id, hub.room_charged(ROOM, match_id, result, now + 10))
}

fn dealt_match(out: &[Out], n: u128) -> Option<String> {
    to(out, n).into_iter().find_map(|m| match m {
        ServerMsg::MatchFound { match_id, .. } => Some(match_id),
        _ => None,
    })
}

#[test]
fn a_room_update_shows_every_seat_and_who_is_present() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    let out = hub.sync_room(room(&[1, 2], 4), vec![(user(2), profile(2))], 0);
    let Some(ServerMsg::RoomUpdate {
        code, host, seats, ..
    }) = to(&out, 1).into_iter().next()
    else {
        panic!("the host sees the lobby: {out:?}");
    };
    assert_eq!(code, "K7PQ2");
    assert_eq!(host, 0, "the host sits in seat 0");
    assert_eq!(seats.len(), 4, "a four-seat room shows four seats");
    assert!(seats[0].ready, "the host is online");
    assert_eq!(
        seats[1].player.as_ref().map(|p| p.name.as_str()),
        Some("Player 2")
    );
    assert!(!seats[1].ready, "player 2 has a seat but no socket");
    assert!(
        seats[2].player.is_none() && seats[3].player.is_none(),
        "two seats are free"
    );
}

#[test]
fn only_the_host_can_start_a_room() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let out = start(&mut hub, 2, 10);
    assert!(
        matches!(to(&out, 2).as_slice(), [ServerMsg::Error { code, .. }] if code == "not_host"),
        "{out:?}"
    );
}

#[test]
fn a_room_starts_only_with_every_seat_filled() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 4), Vec::new(), 0);
    let out = start(&mut hub, 1, 10);
    assert!(
        matches!(to(&out, 1).as_slice(), [ServerMsg::Error { code, .. }] if code == "room_not_full"),
        "two of four seats is not a game carrom-core can deal: {out:?}"
    );
}

#[test]
fn the_first_room_start_asks_for_a_room_card_before_dealing() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let out = start(&mut hub, 1, 10);
    let match_id = charge_of(&out);
    assert_eq!(
        out,
        vec![Out::Effect(Effect::ChargeRoomCard {
            room_id: ROOM,
            host: user(1),
            match_id,
        })],
        "nothing is dealt until the card is paid for"
    );
    assert!(!hub.is_playing(user(1)));

    let dealt = hub.room_charged(ROOM, match_id, ChargeResult::Charged, 20);
    assert_eq!(
        dealt_match(&dealt, 1),
        Some(match_id.to_string()),
        "the match dealt is the one the card was charged for"
    );
    for n in 1..=2 {
        let code = to(&dealt, n).into_iter().find_map(|m| match m {
            ServerMsg::MatchFound { room_code, .. } => Some(room_code),
            _ => None,
        });
        assert_eq!(
            code,
            Some(Some("K7PQ2".to_owned())),
            "player {n} is dealt in, with the room's code"
        );
    }
    assert!(hub.room_in_play(ROOM));
}

#[test]
fn a_host_with_no_room_cards_is_told_and_nothing_starts() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let (_, out) = start_charged(&mut hub, ChargeResult::NoCards, 10);
    assert!(
        matches!(to(&out, 1).as_slice(), [ServerMsg::Error { code, .. }] if code == "no_room_cards"),
        "{out:?}"
    );
    assert!(
        !hub.is_playing(user(1)) && !hub.is_playing(user(2)),
        "no game without a card"
    );
    assert!(
        matches!(start(&mut hub, 1, 30).as_slice(), [Out::Effect(_)]),
        "a failed start can be retried once the host has a card"
    );
}

#[test]
fn every_match_in_a_room_uses_a_room_card_and_counts_on_its_scoreboard() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let (first, _) = start_charged(&mut hub, ChargeResult::Charged, 10);
    let after = send(&mut hub, 2, ClientMsg::Resign, 30);
    assert!(
        !hub.room_in_play(ROOM),
        "the room is back in its lobby after the game"
    );
    let board = to(&after, 1).into_iter().find_map(|m| match m {
        ServerMsg::RoomUpdate { scoreboard, .. } => Some(scoreboard),
        _ => None,
    });
    let board = board.expect("the lobby hears the scoreboard when a match ends");
    assert_eq!(board.len(), 2, "both players are on it: {board:?}");
    assert_eq!(
        board.iter().map(|r| (r.wins, r.games)).collect::<Vec<_>>(),
        vec![(1, 1), (0, 1)],
        "the host won (the other resigned); both played one game"
    );

    let again = charge_of(&start(&mut hub, 1, 40));
    assert_ne!(
        again, first,
        "the second match asks for its own card (the owner's rule: every match uses one)"
    );
}

#[test]
fn a_room_that_cannot_be_dealt_is_refused_before_its_card_is_charged() {
    let mut hub = CarromHub::default();
    for n in 1..=3 {
        online(&mut hub, n, 0);
    }
    // Full, but not a table carrom-core deals: Classic is white against black.
    let three = RoomSnapshot {
        mode: Mode::Classic,
        ..room(&[1, 2, 3], 3)
    };
    hub.sync_room(three, Vec::new(), 0);
    let out = start(&mut hub, 1, 10);
    assert!(
        !out.iter().any(|o| matches!(o, Out::Effect(_))),
        "no card may be charged for a game that cannot be dealt: {out:?}"
    );
    assert!(
        matches!(to(&out, 1).as_slice(), [ServerMsg::Error { code, .. }] if code == "bad_players"),
        "the host is told why it did not start: {out:?}"
    );
}

#[test]
fn a_start_refused_after_its_card_was_charged_is_retried_on_the_same_card() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let paid = charge_of(&start(&mut hub, 1, 10));
    // The guest leaves while the charge is out.
    hub.sync_room(room(&[1], 2), Vec::new(), 0);
    let out = hub.room_charged(ROOM, paid, ChargeResult::Charged, 20);
    assert!(
        matches!(to(&out, 1).as_slice(), [ServerMsg::Error { code, .. }] if code == "room_not_full"),
        "the host hears why nothing started: {out:?}"
    );
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let retry = charge_of(&start(&mut hub, 1, 30));
    assert_eq!(
        retry, paid,
        "the retry asks under the paid match's key, so the card is not taken twice"
    );
    let dealt = hub.room_charged(ROOM, retry, ChargeResult::AlreadyCharged, 40);
    assert_eq!(dealt_match(&dealt, 2), Some(paid.to_string()));
}

#[test]
fn a_lobby_rebuilt_after_a_restart_charges_its_next_match_under_a_new_key() {
    let mut before = CarromHub::default();
    online(&mut before, 1, 0);
    online(&mut before, 2, 0);
    before.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let (paid, _) = start_charged(&mut before, ChargeResult::Charged, 10);

    // A restart: a new hub, rebuilt from the database by the next REST call.
    let mut after = CarromHub::default();
    online(&mut after, 1, 0);
    online(&mut after, 2, 0);
    after.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    assert_ne!(
        charge_of(&start(&mut after, 1, 10)),
        paid,
        "a key counted from zero again would be one already paid, and the game would start free"
    );
}

#[test]
fn a_charge_for_a_start_the_lobby_never_asked_for_starts_nothing() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let paid = charge_of(&start(&mut hub, 1, 10));
    // Closed and opened again while the charge was out.
    hub.close_room(ROOM, RoomClosed::Emptied);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let out = hub.room_charged(ROOM, paid, ChargeResult::Charged, 20);
    assert!(
        out.is_empty() && !hub.is_playing(user(1)),
        "nobody pressed start in this lobby: {out:?}"
    );
}

#[test]
fn a_room_match_finishes_as_a_friendly_and_a_quick_match_as_quick() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    start_charged(&mut hub, ChargeResult::Charged, 10);
    send(&mut hub, 2, ClientMsg::Resign, 30);
    let room_match = hub.take_finished();
    assert_eq!(
        room_match.iter().map(|m| m.kind).collect::<Vec<_>>(),
        vec![MatchKind::Friendly],
        "a room's match pays nothing, and settlement must not have to guess that from room_id"
    );

    for n in 1..=2 {
        send(&mut hub, n, queue(Mode::Freestyle, 2), 40);
    }
    send(&mut hub, 2, ClientMsg::Resign, 50);
    let quick = hub.take_finished();
    assert_eq!(
        quick.iter().map(|m| m.kind).collect::<Vec<_>>(),
        vec![MatchKind::Quick],
        "a quick match is the one kind that pays"
    );
}

#[test]
fn a_closed_room_tells_its_members() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let out = hub.close_room(ROOM, RoomClosed::ByAdmin);
    assert!(
        matches!(to(&out, 2).as_slice(), [ServerMsg::Error { code, .. }] if code == "room_closed"),
        "a guest waiting in the lobby must learn it is gone: {out:?}"
    );
    assert!(
        matches!(to(&start(&mut hub, 1, 10), 1).as_slice(), [ServerMsg::Error { code, .. }] if code == "no_such_room")
    );
}

#[test]
fn an_expired_room_says_it_expired_not_that_the_host_closed_it() {
    let closed = |why| {
        let mut hub = CarromHub::default();
        online(&mut hub, 1, 0);
        online(&mut hub, 2, 0);
        hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
        match to(&hub.close_room(ROOM, why), 2).as_slice() {
            [ServerMsg::Error { code, message }] => (code.clone(), message.clone()),
            other => panic!("the member is told once: {other:?}"),
        }
    };
    let (code, message) = closed(RoomClosed::Expired { idle_minutes: 120 });
    assert_eq!(
        code, "room_closed",
        "the code every app already leaves the lobby on"
    );
    assert_eq!(
        message, "this room expired after 120 minutes without a game",
        "nobody closed it, and the host must not be blamed"
    );
    assert_eq!(
        closed(RoomClosed::ByAdmin).1,
        "a moderator closed this room"
    );
}

#[test]
fn a_room_in_use_is_kept_open_by_every_game_that_starts_or_ends_in_it() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let touch = Out::Effect(Effect::TouchRoom { room_id: ROOM });
    let (_, dealt) = start_charged(&mut hub, ChargeResult::Charged, 10);
    assert!(
        dealt.contains(&touch),
        "a game starting puts the room's expiry a full idle time away: {dealt:?}"
    );
    assert_eq!(
        hub.rooms_in_play(),
        vec![ROOM],
        "the expiry sweep spares a room while its game runs, however long"
    );
    let ended = send(&mut hub, 2, ClientMsg::Resign, 30);
    assert!(
        ended.contains(&touch),
        "and so does it ending, so the idle time counts from the last game: {ended:?}"
    );
    assert!(hub.rooms_in_play().is_empty());
}

#[test]
fn a_room_whose_card_is_being_charged_is_spared_by_the_expiry_sweep() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let match_id = charge_of(&start(&mut hub, 1, 10));
    assert_eq!(
        hub.rooms_in_play(),
        vec![ROOM],
        "closed now, the lobby would be gone when the charge comes back, and \
         the host would pay a card for a game never dealt"
    );
    hub.room_charged(ROOM, match_id, ChargeResult::NoCards, 20);
    assert!(
        hub.rooms_in_play().is_empty(),
        "a start that came to nothing leaves the room to expire as before"
    );
}

// ---- endings missed while away ---------------------------------------------

#[test]
fn a_player_away_when_the_game_ends_hears_the_result_on_reconnecting() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    hub.disconnect(user(2), 2 as ConnId, 1_000);
    let out = send(&mut hub, 1, ClientMsg::Resign, 2_000);
    assert!(
        game_over(&out, 2).is_none(),
        "nothing can reach a player who is away"
    );
    let back = online(&mut hub, 2, 3_000);
    assert_eq!(
        game_over(&back, 2),
        Some((vec![1], EndReason::Resigned)),
        "on reconnecting, the absent player is told the game ended and who won"
    );
    assert!(
        game_over(&online(&mut hub, 2, 4_000), 2).is_none(),
        "the ending is delivered once, not on every reconnect"
    );
}

#[test]
fn a_missed_ending_is_forgotten_after_the_grace_period() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 2, 0);
    hub.disconnect(user(2), 2 as ConnId, 1_000);
    send(&mut hub, 1, ClientMsg::Resign, 2_000);
    let grace = Timing::default().grace_ms;
    hub.tick(3_000);
    hub.tick(3_000 + grace + 1);
    assert!(
        game_over(&online(&mut hub, 2, 4_000 + grace), 2).is_none(),
        "a result older than the grace period is not replayed to a new session"
    );
}

// ---- rules versions -----------------------------------------------------

/// The same game played straight on the core a match should be on, to check
/// the hub against. Never compares the cores with each other: whether rules 1
/// and 2 play a shot alike is not the hub's business.
enum Direct {
    V1(carrom_core_v1::GameState),
    V2(GameState),
}

impl Direct {
    fn new(rules: Rules, mode: Mode, players: u8) -> Self {
        match rules {
            Rules::V1 => {
                let mode: carrom_core_v1::Mode =
                    serde_json::from_value(serde_json::to_value(mode).unwrap()).unwrap();
                Self::V1(carrom_core_v1::GameState::new(
                    carrom_core_v1::GameConfig::new(mode, players),
                ))
            }
            Rules::V2 => Self::V2(GameState::new(GameConfig::new(mode, players))),
        }
    }

    fn v1_shot(shot: &ShotInput) -> carrom_core_v1::ShotInput {
        carrom_core_v1::ShotInput {
            place: shot.place,
            dir_x: shot.dir_x,
            dir_y: shot.dir_y,
            power: shot.power,
        }
    }

    /// Whose strike, and its number.
    fn turn(&self) -> (u8, u32) {
        match self {
            Self::V1(g) => (g.turn, g.shot_number),
            Self::V2(g) => (g.turn, g.shot_number),
        }
    }

    /// A strike this core takes now, varied by `n` so a game moves on: full
    /// power from a free spot on the baseline, at an angle.
    fn strike(&self, n: u32) -> ShotInput {
        let half = match self {
            Self::V1(_) => carrom_core_v1::params::PARAMS.baseline_half,
            Self::V2(_) => carrom_core::params::PARAMS.baseline_half,
        };
        let dir_x = (i64::from(n * 37 % 21) - 10) * 90;
        [0i64, 4, -4, 8, -8, 2, -2, 6, -6, 1, -1, 3, -3, 5, -5, 7, -7]
            .into_iter()
            .map(|j| ShotInput {
                place: half * j / 8,
                dir_x,
                dir_y: 1000,
                power: 1000,
            })
            .find(|shot| match self {
                Self::V1(g) => g.validate(&Self::v1_shot(shot)).is_ok(),
                Self::V2(g) => g.validate(shot).is_ok(),
            })
            .expect("some spot on the baseline is free")
    }

    /// Plays it; the state as JSON and its hash, by this core.
    fn play(&mut self, shot: &ShotInput) -> (serde_json::Value, String) {
        match self {
            Self::V1(g) => {
                carrom_core_v1::apply_shot(g, &Self::v1_shot(shot), |_, _| {}).unwrap();
                (
                    serde_json::to_value(&*g).unwrap(),
                    carrom_core_v1::state_hash(g),
                )
            }
            Self::V2(g) => {
                carrom_core::apply_shot(g, shot, |_, _| {}).unwrap();
                (serde_json::to_value(&*g).unwrap(), state_hash(g))
            }
        }
    }
}

/// `match_found`'s `rules` and `kind` for user `n`.
fn found_as(out: &[Out], n: u128) -> Option<(Option<u32>, Option<wire::MatchKind>, GameState)> {
    to(out, n).into_iter().find_map(|m| match m {
        ServerMsg::MatchFound {
            rules, kind, state, ..
        } => Some((rules, kind, state)),
        _ => None,
    })
}

/// Plays the match `seats` (users, in seat order) are in to its end, each
/// strike by whoever is on turn, checking every result against `direct`.
/// Returns the winners and how many strikes it took.
fn play_out(hub: &mut CarromHub, seats: &[u128], mut direct: Direct) -> (Vec<u8>, u32) {
    let mut now = 10_000;
    for n in 0..2_000 {
        let (shooter, turn) = direct.turn();
        let shot = direct.strike(n);
        let out = send(
            hub,
            seats[usize::from(shooter)],
            ClientMsg::Shoot { turn, shot },
            now,
        );
        let (state, hash) = direct.play(&shot);
        let watcher = seats[(usize::from(shooter) + 1) % seats.len()];
        let result = to(&out, watcher).into_iter().find_map(|m| match m {
            ServerMsg::ShotResult { state, hash, .. } => Some((state, hash)),
            _ => None,
        });
        let (sent, sent_hash) =
            result.unwrap_or_else(|| panic!("strike {n} is played and broadcast: {out:?}"));
        assert_eq!(
            sent_hash, hash,
            "strike {n}: the hash is the match's own core's, which a phone on that version checks"
        );
        assert_eq!(
            serde_json::to_value(&sent).unwrap(),
            state,
            "strike {n}: the state sent is the match's own core's"
        );
        if let Some((winners, reason)) = game_over(&out, watcher) {
            assert_eq!(reason, EndReason::Finished, "the board ended it");
            return (winners, n + 1);
        }
        now += 1_000;
    }
    panic!("2000 strikes and the game has not ended");
}

#[test]
fn apps_on_different_rules_versions_never_share_a_queue() {
    let mut hub = CarromHub::default();
    online_on(&mut hub, 1, Rules::V1, 0);
    online_on(&mut hub, 2, Rules::V2, 0);
    send(&mut hub, 1, queue(Mode::Freestyle, 2), 0);
    let out = send(&mut hub, 2, queue(Mode::Freestyle, 2), 10);
    assert!(
        out.is_empty() && !hub.is_playing(user(1)),
        "a rules-1 app and a rules-2 app would replay every shot apart: {out:?}"
    );
    online_on(&mut hub, 3, Rules::V1, 0);
    let out = send(&mut hub, 3, queue(Mode::Freestyle, 2), 20);
    assert!(
        dealt_match(&out, 1).is_some() && dealt_match(&out, 3).is_some(),
        "the two rules-1 apps meet: {out:?}"
    );
    assert!(!hub.is_playing(user(2)), "the rules-2 app is still waiting");
}

#[test]
fn a_rules_one_app_and_a_newest_app_each_play_a_whole_game_on_their_own_core() {
    let mut hub = CarromHub::default();
    for (pair, rules) in [([1, 2], Rules::V1), ([3, 4], Rules::V2)] {
        let mut out = Vec::new();
        for n in pair {
            online_on(&mut hub, n, rules, 0);
            out = send(&mut hub, n, queue(Mode::Freestyle, 2), 0);
        }
        let (told, kind, state) = found_as(&out, pair[0]).expect("dealt");
        assert_eq!(
            told,
            Some(rules.number()),
            "match_found says the version the match is played on"
        );
        assert_eq!(kind, Some(wire::MatchKind::Quick));
        assert_eq!(
            serde_json::to_value(&state).unwrap(),
            match Direct::new(rules, Mode::Freestyle, 2) {
                Direct::V1(g) => serde_json::to_value(g).unwrap(),
                Direct::V2(g) => serde_json::to_value(g).unwrap(),
            },
            "the opening is the version's own"
        );
    }
    let v1_match = hub.playing[&user(1)];
    let v2_match = hub.playing[&user(3)];
    assert_eq!(
        hub.matches[&v1_match].table.played_by(),
        carrom_core_v1::params::RULES_VERSION,
        "the rules-1 apps' game is held by carrom-core-v1"
    );
    assert_eq!(
        hub.matches[&v2_match].table.played_by(),
        carrom_core::params::RULES_VERSION,
        "the newest apps' game is held by carrom-core"
    );

    let (v1_winners, v1_strikes) = play_out(
        &mut hub,
        &[1, 2],
        Direct::new(Rules::V1, Mode::Freestyle, 2),
    );
    let (v2_winners, v2_strikes) = play_out(
        &mut hub,
        &[3, 4],
        Direct::new(Rules::V2, Mode::Freestyle, 2),
    );
    assert!(!v1_winners.is_empty() && !v2_winners.is_empty());
    assert!(
        v1_strikes >= 10 && v2_strikes >= 10,
        "two whole games, to a cleared board or the target: {v1_strikes} and {v2_strikes} strikes"
    );
    let finished = hub.take_finished();
    assert_eq!(finished.len(), 2, "both are recorded");
}

#[test]
fn a_socket_that_names_no_version_is_on_rules_one() {
    // ws.rs reads an absent `rules` as this, the version every build before
    // versions plays; its match is then dealt on carrom-core-v1.
    let rules = Rules::named(None).unwrap();
    assert_eq!(rules.number(), carrom_core_v1::params::RULES_VERSION);
    let mut hub = CarromHub::default();
    let mut out = Vec::new();
    for n in 1..=2 {
        online_on(&mut hub, n, rules, 0);
        out = send(&mut hub, n, queue(Mode::Classic, 2), 0);
    }
    assert_eq!(
        found_as(&out, 2).map(|f| f.0),
        Some(Some(carrom_core_v1::params::RULES_VERSION))
    );
}

#[test]
fn an_app_updated_mid_game_hears_rules_mismatch_and_its_seat_stays_away() {
    let mut hub = CarromHub::default();
    for n in 1..=2 {
        online_on(&mut hub, n, Rules::V1, 0);
        send(&mut hub, n, queue(Mode::Freestyle, 2), 0);
    }
    // Player 2 updates the app, which reconnects on the newer version.
    let back = hub.connect(
        user(2),
        22,
        profile(2),
        Rules::V2,
        Features::default(),
        1_000,
    );
    let told = to(&back, 2);
    assert!(
        matches!(told.as_slice(), [ServerMsg::Error { code, .. }] if code == "rules_mismatch"),
        "no state_resume: the new app cannot replay the old game's shots: {told:?}"
    );
    assert!(
        to(&back, 1).contains(&ServerMsg::PlayerDisconnected {
            player: 1,
            grace_seconds: 60
        }),
        "the opponent sees the seat away, as for any absence"
    );

    let shot = send(&mut hub, 1, shoot(0), 2_000);
    assert!(
        to(&shot, 2).is_empty(),
        "the new app is sent nothing of a game it cannot play: {shot:?}"
    );
    let theirs = hub.handle(user(2), 22, shoot(1), 3_000);
    assert!(
        matches!(to(&theirs, 2).as_slice(), [ServerMsg::Error { code, .. }] if code == "rules_mismatch"),
        "and cannot shoot in it: {theirs:?}"
    );
    hub.disconnect(user(2), 22, 30_000);
    assert!(
        game_over(&hub.tick(59_999), 1).is_none(),
        "going again does not restart the grace, nor end it early"
    );
    assert_eq!(
        game_over(&hub.tick(61_000), 1),
        Some((vec![0], EndReason::Abandoned)),
        "the grace runs out from when the old app left, then the seat forfeits"
    );
}

#[test]
fn a_member_whose_app_is_on_another_version_is_taken_out_of_the_room() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    let out = online_on(&mut hub, 2, Rules::V1, 10);
    assert!(
        matches!(
            to(&out, 2).as_slice(),
            [ServerMsg::Error { code, message }] if code == "rules_mismatch" && message.contains("rules 2; your app plays 1")
        ),
        "the member is told, with both numbers: {out:?}"
    );
    assert!(
        out.contains(&Out::Effect(Effect::LeaveRoom {
            room_id: ROOM,
            user: user(2)
        })),
        "and leaves the room in the database, as DELETE /rooms/{{id}} would: {out:?}"
    );
    let lobby = to(&out, 1).into_iter().find_map(|m| match m {
        ServerMsg::RoomUpdate { seats, .. } => Some(seats),
        _ => None,
    });
    assert!(
        lobby.is_some_and(|seats| seats[1].player.is_none()),
        "the host sees the seat free again"
    );
    assert!(
        matches!(to(&start(&mut hub, 1, 20), 1).as_slice(), [ServerMsg::Error { code, .. }] if code == "room_not_full"),
        "and cannot start with a player who could not play"
    );
}

#[test]
fn a_member_mid_game_elsewhere_is_taken_out_of_a_room_on_another_version_at_once() {
    let mut hub = CarromHub::default();
    // Player 1 waits in a rules-1 room with player 3, and plays a rules-1
    // quick match against player 2 meanwhile.
    online_on(&mut hub, 1, Rules::V1, 0);
    online_on(&mut hub, 3, Rules::V1, 0);
    hub.sync_room(
        RoomSnapshot {
            rules: Rules::V1,
            ..room(&[1, 3], 2)
        },
        Vec::new(),
        0,
    );
    online_on(&mut hub, 2, Rules::V1, 0);
    send(&mut hub, 1, queue(Mode::Freestyle, 2), 0);
    send(&mut hub, 2, queue(Mode::Freestyle, 2), 0);
    assert!(hub.is_playing(user(1)));

    // The app updates and reconnects on the newer version.
    let out = hub.connect(
        user(1),
        11,
        profile(1),
        Rules::V2,
        Features::default(),
        1_000,
    );
    assert!(
        out.contains(&Out::Effect(Effect::LeaveRoom {
            room_id: ROOM,
            user: user(1)
        })),
        "the room can never deal them in, so they leave it now, not at its next change: {out:?}"
    );
    let told: Vec<String> = to(&out, 1)
        .into_iter()
        .filter_map(|m| match m {
            ServerMsg::Error { code, message } if code == "rules_mismatch" => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(
        told.len(),
        2,
        "told once about the game and once about the room: {told:?}"
    );
    let lobby = to(&out, 3).into_iter().find_map(|m| match m {
        ServerMsg::RoomUpdate { seats, .. } => Some(seats),
        _ => None,
    });
    assert!(
        lobby.is_some_and(
            |seats| seats[0].player.as_ref().map(|p| p.public_id.as_str()) == Some("P00003")
        ),
        "the member left in the room sees the seat freed and hosts it"
    );

    // Back on the room's own version mid-game, nothing is left.
    let mut hub = CarromHub::default();
    for n in 1..=2 {
        online(&mut hub, n, 0);
    }
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    start_charged(&mut hub, ChargeResult::Charged, 10);
    let back = online(&mut hub, 1, 20);
    assert!(
        !back
            .iter()
            .any(|o| matches!(o, Out::Effect(Effect::LeaveRoom { .. }))),
        "a player in the room's own game on its version stays: {back:?}"
    );
}

#[test]
fn a_room_start_with_a_member_on_another_version_is_refused_before_the_card() {
    let mut hub = CarromHub::default();
    online(&mut hub, 1, 0);
    online(&mut hub, 2, 0);
    hub.sync_room(room(&[1, 2], 2), Vec::new(), 0);
    // However they got there, a member whose socket is on another version is
    // never dealt in: the last check before a card is charged.
    hub.online.get_mut(&user(2)).unwrap().rules = Rules::V1;
    let out = start(&mut hub, 1, 10);
    assert!(
        !out.iter().any(|o| matches!(o, Out::Effect(_))),
        "nothing is charged: {out:?}"
    );
    assert!(
        matches!(
            to(&out, 1).as_slice(),
            [ServerMsg::Error { code, message }] if code == "rules_mismatch" && message.contains("rules 1; this room plays 2")
        ),
        "the host is told who, with both numbers: {out:?}"
    );
}

#[test]
fn a_room_plays_its_own_version_and_says_so() {
    let mut hub = CarromHub::default();
    online_on(&mut hub, 1, Rules::V1, 0);
    online_on(&mut hub, 2, Rules::V1, 0);
    hub.sync_room(
        RoomSnapshot {
            rules: Rules::V1,
            ..room(&[1, 2], 2)
        },
        Vec::new(),
        0,
    );
    let (_, dealt) = start_charged(&mut hub, ChargeResult::Charged, 10);
    let (rules, kind, _) = found_as(&dealt, 2).expect("dealt");
    assert_eq!(rules, Some(carrom_core_v1::params::RULES_VERSION));
    assert_eq!(
        kind,
        Some(wire::MatchKind::Friendly),
        "a room's game is a friendly"
    );
}

// ---- three players --------------------------------------------------------

/// The three-player match dealt from `out` to user 1.
fn three_dealt(out: &[Out]) -> GameState {
    let (_, _, state) = found_as(out, 1).unwrap_or_else(|| panic!("dealt: {out:?}"));
    state
}

#[test]
fn a_three_seat_freestyle_room_starts_with_three() {
    let mut hub = CarromHub::default();
    for n in 1..=3 {
        online(&mut hub, n, 0);
    }
    hub.sync_room(room(&[1, 2, 3], 3), Vec::new(), 0);
    let (_, dealt) = start_charged(&mut hub, ChargeResult::Charged, 10);
    let state = three_dealt(&dealt);
    assert_eq!(state.config.players, 3);
    assert_eq!(state.config.mode, Mode::Freestyle);
    for n in 1..=3 {
        assert!(hub.is_playing(user(n)), "player {n} is dealt in");
    }
}

#[test]
fn three_of_a_four_seat_freestyle_room_start_as_three() {
    let mut hub = CarromHub::default();
    for n in 1..=3 {
        online(&mut hub, n, 0);
    }
    hub.sync_room(room(&[1, 2, 3], 4), Vec::new(), 0);
    let (_, dealt) = start_charged(&mut hub, ChargeResult::Charged, 10);
    let state = three_dealt(&dealt);
    assert_eq!(
        (state.config.players, state.config.mode),
        (3, Mode::Freestyle),
        "the members present play, the empty fourth side sits out"
    );
    let players = to(&dealt, 3).into_iter().find_map(|m| match m {
        ServerMsg::MatchFound { players, you, .. } => Some((players.len(), you)),
        _ => None,
    });
    assert_eq!(players, Some((3, 2)), "in seat order: bottom, right, top");
}

#[test]
fn three_of_a_four_seat_classic_room_play_freestyle_only_when_asked() {
    let mut hub = CarromHub::default();
    for n in 1..=3 {
        online(&mut hub, n, 0);
    }
    let classic = RoomSnapshot {
        mode: Mode::Classic,
        ..room(&[1, 2, 3], 4)
    };
    hub.sync_room(classic, Vec::new(), 0);
    let out = start(&mut hub, 1, 10);
    assert!(
        !out.iter().any(|o| matches!(o, Out::Effect(_))),
        "a Classic room never turns into Freestyle unasked, and costs nothing to refuse: {out:?}"
    );
    assert!(
        matches!(
            to(&out, 1).as_slice(),
            [ServerMsg::Error { code, message }] if code == "bad_players" && message.contains("start as Freestyle")
        ),
        "{out:?}"
    );

    let asked = send(
        &mut hub,
        1,
        ClientMsg::RoomStart {
            room_id: ROOM.to_string(),
            mode: Some(Mode::Freestyle),
        },
        20,
    );
    let match_id = charge_of(&asked);
    let dealt = hub.room_charged(ROOM, match_id, ChargeResult::Charged, 30);
    let state = three_dealt(&dealt);
    assert_eq!(
        (state.config.players, state.config.mode),
        (3, Mode::Freestyle)
    );

    // The mode was for that game only.
    for n in 1..=3 {
        send(&mut hub, n, ClientMsg::Resign, 40);
    }
    hub.sync_room(
        RoomSnapshot {
            mode: Mode::Classic,
            ..room(&[1, 2, 3, 4], 4)
        },
        vec![(user(4), profile(4))],
        0,
    );
    online(&mut hub, 4, 50);
    let (_, dealt) = start_charged(&mut hub, ChargeResult::Charged, 60);
    let state = found_as(&dealt, 1).expect("dealt").2;
    assert_eq!(
        (state.config.players, state.config.mode),
        (4, Mode::Classic),
        "the room keeps its own mode"
    );
}

#[test]
fn a_rules_one_room_cannot_start_three_of_four() {
    let mut hub = CarromHub::default();
    for n in 1..=3 {
        online_on(&mut hub, n, Rules::V1, 0);
    }
    hub.sync_room(
        RoomSnapshot {
            rules: Rules::V1,
            ..room(&[1, 2, 3], 4)
        },
        Vec::new(),
        0,
    );
    let out = send(
        &mut hub,
        1,
        ClientMsg::RoomStart {
            room_id: ROOM.to_string(),
            mode: Some(Mode::Freestyle),
        },
        10,
    );
    assert!(
        matches!(to(&out, 1).as_slice(), [ServerMsg::Error { code, .. }] if code == "room_not_full"),
        "rules 1 has no three-player game: {out:?}"
    );
}

#[test]
fn in_a_three_player_game_the_others_play_on_after_one_resigns() {
    let mut hub = CarromHub::default();
    for n in 1..=3 {
        online(&mut hub, n, 0);
    }
    hub.sync_room(room(&[1, 2, 3], 3), Vec::new(), 0);
    start_charged(&mut hub, ChargeResult::Charged, 10);
    let out = send(&mut hub, 2, ClientMsg::Resign, 20);
    assert!(game_over(&out, 1).is_none(), "two are left: play on");
    let out = send(
        &mut hub,
        1,
        ClientMsg::Shoot {
            turn: 0,
            shot: SOFT,
        },
        30,
    );
    assert_eq!(
        has_turn(&out, 3).map(|(_, player, _)| player),
        Some(2),
        "seat 1 has gone, so a strike that sinks nothing passes play from seat 0 to seat 2"
    );
}

/// Clears the board but for the queen's having been covered, so that the next
/// strike that sinks nothing ends a Freestyle game on the scores.
fn board_all_but_ended(scores: [i32; 4]) -> impl FnOnce(&mut GameState) {
    move |state| {
        for piece in state.pieces.iter_mut().skip(1) {
            piece.on_board = false;
        }
        state.queen = carrom_core::Queen::Covered(0);
        state.scores = scores;
    }
}

/// A soft strike straight up from the middle of the baseline: it sinks nothing.
const SOFT: ShotInput = ShotInput {
    place: 0,
    dir_x: 0,
    dir_y: 1000,
    power: 150,
};

#[test]
fn a_freestyle_board_cleared_after_the_leader_left_goes_to_the_best_remaining_score() {
    for players in [3u8, 4] {
        let mut hub = CarromHub::default();
        let members: Vec<u128> = (1..=u128::from(players)).collect();
        for &n in &members {
            online(&mut hub, n, 0);
        }
        hub.sync_room(room(&members, players), Vec::new(), 0);
        start_charged(&mut hub, ChargeResult::Charged, 10);
        let match_id = hub.playing[&user(1)];
        // Seat 1 leads, then resigns; seats 0 and 2 tie for best of the rest.
        let scores = [70, 150, 70, 20];
        hub.matches
            .get_mut(&match_id)
            .unwrap()
            .table
            .rewrite(board_all_but_ended(scores));
        send(&mut hub, 2, ClientMsg::Resign, 20);
        let out = send(
            &mut hub,
            1,
            ClientMsg::Shoot {
                turn: 0,
                shot: SOFT,
            },
            30,
        );
        assert_eq!(
            game_over(&out, 1),
            Some((vec![0, 2], EndReason::Finished)),
            "{players} players: a seat that left never wins; the best score still in does, \
             ties sharing (it used to end with nobody winning)"
        );
    }
}

#[test]
fn a_freestyle_rules_winner_still_in_wins_as_before() {
    let mut hub = CarromHub::default();
    matched(&mut hub, Mode::Freestyle, 4, 0);
    let match_id = hub.playing[&user(1)];
    hub.matches
        .get_mut(&match_id)
        .unwrap()
        .table
        .rewrite(board_all_but_ended([150, 70, 70, 20]));
    send(&mut hub, 4, ClientMsg::Resign, 20);
    let out = send(
        &mut hub,
        1,
        ClientMsg::Shoot {
            turn: 0,
            shot: SOFT,
        },
        30,
    );
    assert_eq!(game_over(&out, 1), Some((vec![0], EndReason::Finished)));
}
