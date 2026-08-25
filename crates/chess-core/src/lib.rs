//! Authoritative chess rules and clock arithmetic for ChessMate.
//!
//! Everything here is server-side truth. The Flutter client runs its own rules
//! implementation (dartchess) for UI affordances only; see
//! `docs/adr/0003-two-chess-implementations.md` for why there are two and how
//! they are kept honest.

pub mod clock;
pub mod game;

pub use clock::{Clock, ClockError, Side};
pub use game::{FenError, Game, MoveError, PlayedMove, Status};
