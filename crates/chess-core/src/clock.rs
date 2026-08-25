//! Server-authoritative chess clock.
//!
//! The clock never reads the wall clock itself. Every operation takes an explicit
//! `now_ms` supplied by the caller, which makes flag-fall deterministic and unit
//! testable, and keeps a single source of time on the server.

use serde::{Deserialize, Serialize};

/// Which side of the clock. Mirrors `shakmaty::Color` but keeps this module
/// free of chess semantics so it can be tested in isolation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    White,
    Black,
}

impl Side {
    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Side::White => Side::Black,
            Side::Black => Side::White,
        }
    }

    fn index(self) -> usize {
        match self {
            Side::White => 0,
            Side::Black => 1,
        }
    }
}

/// A Fischer-increment clock for two players.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clock {
    increment_ms: u64,
    remaining_ms: [u64; 2],
    /// Side whose clock is currently running.
    turn: Side,
    /// When the running side's turn began.
    turn_started_at_ms: u64,
}

impl Clock {
    /// Create a clock for a `initial+increment` time control, e.g. 3+2 is
    /// `Clock::new(180_000, 2_000, now)`.
    #[must_use]
    pub fn new(initial_ms: u64, increment_ms: u64, start_at_ms: u64) -> Self {
        Self {
            increment_ms,
            remaining_ms: [initial_ms, initial_ms],
            turn: Side::White,
            turn_started_at_ms: start_at_ms,
        }
    }

    #[must_use]
    pub fn turn(&self) -> Side {
        self.turn
    }

    /// Time left for `side` as of `now_ms`, counting down the running clock.
    /// Saturates at zero rather than underflowing.
    #[must_use]
    pub fn remaining_ms(&self, side: Side, now_ms: u64) -> u64 {
        let base = self.remaining_ms[side.index()];
        if side == self.turn {
            base.saturating_sub(now_ms.saturating_sub(self.turn_started_at_ms))
        } else {
            base
        }
    }

    /// The side whose flag has fallen as of `now_ms`, if any.
    #[must_use]
    pub fn flagged(&self, now_ms: u64) -> Option<Side> {
        (self.remaining_ms(self.turn, now_ms) == 0).then_some(self.turn)
    }

    /// Record that the side to move played at `now_ms`: deduct their elapsed
    /// time, add the increment, and hand the clock over.
    ///
    /// # Errors
    /// Returns [`ClockError::Flagged`] if the mover was already out of time, in
    /// which case the clock is left untouched for the caller to adjudicate.
    pub fn on_move(&mut self, now_ms: u64) -> Result<(), ClockError> {
        let mover = self.turn;
        let left = self.remaining_ms(mover, now_ms);
        if left == 0 {
            return Err(ClockError::Flagged(mover));
        }
        self.remaining_ms[mover.index()] = left + self.increment_ms;
        self.turn = mover.other();
        self.turn_started_at_ms = now_ms;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ClockError {
    #[error("{0:?} ran out of time")]
    Flagged(Side),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3+2 blitz: a two-second move costs two seconds and gains two back.
    #[test]
    fn increment_is_applied_after_the_move() {
        let mut c = Clock::new(180_000, 2_000, 0);
        c.on_move(2_000).unwrap();
        assert_eq!(c.remaining_ms(Side::White, 2_000), 180_000);
        assert_eq!(c.turn(), Side::Black);
    }

    #[test]
    fn running_clock_counts_down_and_idle_clock_does_not() {
        let c = Clock::new(60_000, 0, 0);
        assert_eq!(c.remaining_ms(Side::White, 10_000), 50_000);
        assert_eq!(c.remaining_ms(Side::Black, 10_000), 60_000);
    }

    #[test]
    fn flag_falls_only_for_the_side_to_move() {
        let c = Clock::new(1_000, 0, 0);
        assert_eq!(c.flagged(999), None);
        assert_eq!(c.flagged(1_000), Some(Side::White));
        assert_eq!(c.flagged(5_000), Some(Side::White));
    }

    #[test]
    fn moving_after_the_flag_is_rejected_and_leaves_the_clock_intact() {
        let mut c = Clock::new(1_000, 5_000, 0);
        let before = c.clone();
        assert_eq!(c.on_move(2_000), Err(ClockError::Flagged(Side::White)));
        assert_eq!(c, before, "a rejected move must not bank the increment");
    }

    /// Time cannot be created by moving instantly in a zero-increment game.
    #[test]
    fn zero_increment_never_gains_time() {
        let mut c = Clock::new(60_000, 0, 0);
        for t in 1..=10 {
            c.on_move(t * 100).unwrap();
        }
        let total = c.remaining_ms(Side::White, 1_000) + c.remaining_ms(Side::Black, 1_000);
        assert!(total <= 120_000, "clock manufactured time: {total}");
    }
}
