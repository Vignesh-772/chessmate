# 0003 — Two chess implementations, kept honest by a conformance corpus

Status: accepted · 2026-08-25

## Context
An earlier plan compiled `shakmaty` into the Flutter app via
`flutter_rust_bridge`, so client and server shared one rules implementation and
could not disagree. That was the strongest argument for Rust on the server.

## Decision
The client uses `dartchess`; the server uses `shakmaty`. No FFI bridge for chess
rules. A shared conformance corpus is run against both.

## Why
The client's rules are **UI affordances only**. They decide where to draw
legal-move dots and whether to send a move optimistically. The server is
authoritative, so a divergence produces a bad UX moment — the client offers a
move the server then rejects — and never a cheat or a corrupted game. That is a
much lower severity than a shared-core argument implies.

Against that: the FRB bridge was the single riskiest item in Phase 0, and it
would have blocked the first playable build on getting native codegen working
on two physical devices.

Note both libraries are by the same author and `dartchess` is a port of
`shakmaty`, so they start aligned. The risk is drift over time, not initial
disagreement.

## Consequences
- **A conformance corpus is mandatory, not optional.** A shared fixture file of
  positions with expected legal moves and termination states, run in both CI
  jobs. It is cheaper than the bridge and catches drift before a user does.
  Owed by end of Phase 1.
- Protocol types are hand-written in Dart against `crates/protocol`. Golden JSON
  tests pin the encoding so a Rust-side change that would break the client fails
  CI.
- Revisit the bridge in Phase 2 if desired — the native toolchain exists by then
  for Stockfish anyway, so the marginal cost is at its lowest.
