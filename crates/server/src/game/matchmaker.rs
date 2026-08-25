//! Pairing players by rating.
//!
//! The window starts tight and widens: a close game is worth waiting a little
//! for, and an endless wait is worth nobody's time. After the window has opened
//! all the way, the caller is told to offer a bot game rather than leaving
//! somebody staring at a spinner — an empty lobby is how small player bases die.

use std::collections::HashMap;

use uuid::Uuid;

/// How wide the search starts, in rating points.
const INITIAL_WINDOW: f64 = 50.0;
/// How wide it is allowed to get.
const MAX_WINDOW: f64 = 400.0;
/// How long it takes to get there.
const WIDEN_OVER_MS: u64 = 60_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    pub player: Uuid,
    pub rating: f64,
    pub queued_at_ms: u64,
}

impl Waiting {
    /// How far this player is currently willing to look.
    #[must_use]
    pub fn window(&self, now_ms: u64) -> f64 {
        let waited = now_ms.saturating_sub(self.queued_at_ms) as f64;
        let fraction = (waited / WIDEN_OVER_MS as f64).clamp(0.0, 1.0);
        INITIAL_WINDOW + (MAX_WINDOW - INITIAL_WINDOW) * fraction
    }

    /// True once waiting any longer is unlikely to help.
    #[must_use]
    pub fn should_offer_bot(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.queued_at_ms) >= WIDEN_OVER_MS
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pairing {
    pub time_control: String,
    pub white: Uuid,
    pub black: Uuid,
}

/// One queue per time control. Somebody waiting for blitz is not waiting for
/// rapid, and pooling them would pair people into games they did not ask for.
#[derive(Debug, Default)]
pub struct Matchmaker {
    queues: HashMap<String, Vec<Waiting>>,
}

impl Matchmaker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn leave(&mut self, player: Uuid) {
        for queue in self.queues.values_mut() {
            queue.retain(|w| w.player != player);
        }
    }

    #[must_use]
    pub fn waiting_in(&self, time_control: &str) -> usize {
        self.queues.get(time_control).map_or(0, Vec::len)
    }

    /// Adds a player and pairs them immediately if somebody suitable is waiting.
    ///
    /// `colour_seed` decides who gets White. It is a parameter rather than a
    /// random call so the caller owns the randomness and tests stay deterministic.
    /// Convenience for callers with nobody blocked.
    pub fn join(
        &mut self,
        time_control: &str,
        player: Uuid,
        rating: f64,
        now_ms: u64,
        colour_seed: bool,
    ) -> Option<Pairing> {
        self.join_avoiding(time_control, player, rating, now_ms, colour_seed, &[])
    }

    /// Adds a player and pairs them, never with anybody in `avoid`.
    ///
    /// `avoid` is the symmetric block list: if either player has blocked the
    /// other they must not meet, or blocking would achieve nothing beyond
    /// hiding one name.
    pub fn join_avoiding(
        &mut self,
        time_control: &str,
        player: Uuid,
        rating: f64,
        now_ms: u64,
        colour_seed: bool,
        avoid: &[Uuid],
    ) -> Option<Pairing> {
        let queue = self.queues.entry(time_control.to_owned()).or_default();
        queue.retain(|w| w.player != player);

        let candidate = Waiting {
            player,
            rating,
            queued_at_ms: now_ms,
        };

        // Judged by the MORE patient of the two windows.
        //
        // Requiring both to be willing sounds fairer and deadlocks: a player who
        // has waited a full minute would never be matched with anyone who just
        // arrived, so exactly the people waiting longest would keep waiting.
        // MAX_WINDOW is what protects the fresh player instead — 400 points is
        // the worst case that can happen to them, and only because somebody else
        // has already waited a minute for it. Most players would rather have a
        // slightly lopsided game now than a fair one in three minutes.
        let best = queue
            .iter()
            .enumerate()
            .filter(|(_, waiting)| {
                if avoid.contains(&waiting.player) {
                    return false;
                }
                let gap = (waiting.rating - rating).abs();
                gap <= waiting.window(now_ms).max(candidate.window(now_ms))
            })
            .min_by(|(_, a), (_, b)| {
                (a.rating - rating)
                    .abs()
                    .partial_cmp(&(b.rating - rating).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(index, _)| index);

        match best {
            Some(index) => {
                let opponent = queue.remove(index);
                let (white, black) = if colour_seed {
                    (player, opponent.player)
                } else {
                    (opponent.player, player)
                };
                Some(Pairing {
                    time_control: time_control.to_owned(),
                    white,
                    black,
                })
            }
            None => {
                queue.push(candidate);
                None
            }
        }
    }

    /// Everyone who has waited long enough to be offered a bot game.
    #[must_use]
    pub fn stale(&self, now_ms: u64) -> Vec<Uuid> {
        self.queues
            .values()
            .flatten()
            .filter(|w| w.should_offer_bot(now_ms))
            .map(|w| w.player)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn the_first_player_waits() {
        let mut mm = Matchmaker::new();
        assert_eq!(mm.join("3+2", player(1), 1500.0, 0, true), None);
        assert_eq!(mm.waiting_in("3+2"), 1);
    }

    #[test]
    fn two_close_ratings_pair_at_once() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        let pairing = mm.join("3+2", player(2), 1520.0, 100, true).unwrap();
        assert_eq!(pairing.white, player(2));
        assert_eq!(pairing.black, player(1));
        assert_eq!(mm.waiting_in("3+2"), 0, "both left the queue");
    }

    #[test]
    fn the_colour_seed_decides_who_is_white() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        let pairing = mm.join("3+2", player(2), 1500.0, 0, false).unwrap();
        assert_eq!(pairing.white, player(1));
        assert_eq!(pairing.black, player(2));
    }

    #[test]
    fn a_wide_gap_does_not_pair_immediately() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1200.0, 0, true);
        assert_eq!(
            mm.join("3+2", player(2), 1900.0, 0, true),
            None,
            "700 points apart is not a game either of them wants"
        );
        assert_eq!(mm.waiting_in("3+2"), 2);
    }

    #[test]
    fn the_window_widens_with_waiting() {
        let waiting = Waiting {
            player: player(1),
            rating: 1500.0,
            queued_at_ms: 0,
        };
        assert!((waiting.window(0) - INITIAL_WINDOW).abs() < 0.001);
        assert!(waiting.window(30_000) > INITIAL_WINDOW);
        assert!((waiting.window(60_000) - MAX_WINDOW).abs() < 0.001);
        assert!(
            (waiting.window(600_000) - MAX_WINDOW).abs() < 0.001,
            "it stops widening at the maximum"
        );
    }

    #[test]
    fn a_long_wait_eventually_accepts_a_wider_gap() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        // A minute later both sides will look 400 points either way.
        let pairing = mm.join("3+2", player(2), 1850.0, 60_000, true);
        assert!(pairing.is_some());
    }

    #[test]
    fn the_more_patient_player_sets_the_window() {
        // Player 1 has waited a full minute, so they will look 400 points away
        // and a fresh arrival at 1850 is acceptable to the pool.
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        assert!(mm.join("3+2", player(2), 1850.0, 60_000, true).is_some());

        // When neither has waited, the tight window still applies.
        let mut fresh = Matchmaker::new();
        fresh.join("3+2", player(1), 1500.0, 59_000, true);
        assert_eq!(
            fresh.join("3+2", player(2), 1850.0, 59_100, true),
            None,
            "a 350-point gap between two players who just arrived is not a game"
        );
    }

    #[test]
    fn the_gap_is_capped_however_long_anyone_waits() {
        // The protection for a fresh arrival is the absolute maximum, not a
        // veto: they can be pulled 400 points, never further.
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        assert_eq!(
            mm.join("3+2", player(2), 1950.0, 600_000, true),
            None,
            "450 points apart is beyond the cap no matter how long the wait"
        );
    }

    #[test]
    fn the_closest_opponent_is_chosen() {
        // Ratings chosen so nobody in the queue pairs with anybody else first —
        // otherwise the queue is empty by the time the fourth player arrives.
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1300.0, 0, true);
        mm.join("3+2", player(2), 1495.0, 0, true);
        mm.join("3+2", player(3), 1700.0, 0, true);
        assert_eq!(mm.waiting_in("3+2"), 3, "none of them should have paired");

        let pairing = mm.join("3+2", player(4), 1500.0, 0, true).unwrap();
        assert_eq!(pairing.black, player(2), "1495 is the nearest to 1500");
    }

    #[test]
    fn time_controls_have_separate_queues() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        assert_eq!(
            mm.join("15+10", player(2), 1500.0, 0, true),
            None,
            "somebody waiting for blitz is not waiting for rapid"
        );
        assert_eq!(mm.waiting_in("3+2"), 1);
        assert_eq!(mm.waiting_in("15+10"), 1);
    }

    #[test]
    fn leaving_removes_a_player_from_every_queue() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        mm.join("15+10", player(1), 1500.0, 0, true);
        mm.leave(player(1));
        assert_eq!(mm.waiting_in("3+2"), 0);
        assert_eq!(mm.waiting_in("15+10"), 0);
    }

    #[test]
    fn rejoining_does_not_duplicate_a_player() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        mm.join("3+2", player(1), 1500.0, 500, true);
        assert_eq!(mm.waiting_in("3+2"), 1);
    }

    #[test]
    fn a_blocked_player_is_never_paired_with() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        // Perfect rating match, but they have blocked each other.
        assert_eq!(
            mm.join_avoiding("3+2", player(2), 1500.0, 0, true, &[player(1)]),
            None,
            "blocking has to mean not meeting, not just not seeing a name"
        );
        assert_eq!(mm.waiting_in("3+2"), 2, "both are still looking");
    }

    #[test]
    fn blocking_one_player_does_not_block_everybody() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        mm.join("3+2", player(2), 1505.0, 0, true);
        // 1 and 2 pair with each other, so queue a third.
        mm.join("3+2", player(3), 1500.0, 0, true);
        let pairing = mm.join_avoiding("3+2", player(4), 1500.0, 0, true, &[player(9)]);
        assert!(pairing.is_some());
    }

    #[test]
    fn a_long_wait_is_offered_a_bot_rather_than_a_spinner() {
        let mut mm = Matchmaker::new();
        mm.join("3+2", player(1), 1500.0, 0, true);
        assert!(mm.stale(30_000).is_empty());
        assert_eq!(mm.stale(60_000), vec![player(1)]);
    }
}
