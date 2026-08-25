# 0002 — Rust for the backend

Status: accepted · 2026-08-25
Supersedes an earlier Node + TypeScript recommendation.

## Context
The server is authoritative: it validates every move, owns both clocks, runs
matchmaking, and computes ratings. Node/TypeScript was the initial
recommendation on development-velocity grounds.

## Decision
Rust, as a single Axum service handling both REST and WebSocket.

## Why
Not throughput. One Node instance handles thousands of concurrent games and
validating a move is microseconds of work; at our scale nobody would notice the
difference.

The real reasons are narrower and honest:
- `shakmaty` is a more rigorous rules implementation than `chess.js`, and rules
  correctness is the one thing this server absolutely cannot get wrong.
- Fair-play analysis (centipawn loss across thousands of games) is CPU-bound
  batch work where Rust wins outright.
- `sqlx` checks SQL at compile time.
- No GC pauses in a clock-authoritative service. Minor, but real.

## Consequences
- **This is a preference call, not a decisive one.** The original argument for
  Rust was a chess core shared with the client via `flutter_rust_bridge`; ADR
  0003 dropped that, which removed the strongest reason. The remaining reasons
  are genuine but secondary.
- Budget +2–3 weeks against the Node equivalent, concentrated in the WebSocket
  gateway and room management. Stateful async Rust is where teams new to the
  language lose time.
- Auth integrations (Google/Apple JWKS, Game Center signatures, Play Games code
  exchange) are hand-rolled rather than library calls.
- **Reconsider if the first WebSocket room manager takes materially longer than
  planned.** That is the early signal, and it is cheap to act on then.
