# 0005 — Licensing posture: deferred, with one guardrail now

Status: accepted (decision deferred) · 2026-08-25

## Context
Stockfish and `shakmaty` are both GPL-3.0-or-later. The client links both and
ships through two app stores, so the client must be GPLv3 and its source
offered. Whether to embrace that publicly is a product decision.

## Decision
**Defer the public/private decision until there is a working version.** Adopt
the `cargo-deny` allow-list now.

## Why deferring is safe
The licensing decision changes zero lines of code. Stockfish and `shakmaty` go
in either way; the only thing that changes is whether we publish. There is
nothing to "fix later" — there is only a decision to make later.

## Why the guardrail cannot wait
Two questions decide copyleft, and only one combination is dangerous:

|                | Compiled into the server binary | Separate process, over a protocol |
|----------------|--------------------------------|-----------------------------------|
| **GPL** code   | Server is GPL, but source is owed only to whoever *receives the binary* — nobody. Safe. | Not a derivative work. Safe. |
| **AGPL** code  | Section 13 makes *network use* a trigger, and players are network users. **Must publish the server.** | Not a derivative work. Safe. |

One box is the trap: an AGPL crate compiled into the server. It arrives as a
transitive dependency nobody read the licence field of, and is discovered months
later when it is expensive. `deny.toml` uses an **allow-list, not a deny-list**,
because you cannot deny-list a licence you have not heard of yet.

## The second trap: distributing the server
GPL triggers on handing someone a binary. We never do — until someone asks. The
likely route is a contributor to the (eventually public) client repo asking what
to point the app at, and the helpful answer being a server image. That is
distribution, and `shakmaty` is in that binary.

Mitigation: a `crates/dev-stub` server, protocol-complete and containing none of
the matchmaking, rating, fair-play or config logic. Owed in Phase 5, before the
repo could go public in Phase 8.

## Open questions for when we decide
- Publish the client under GPLv3 as Lichess does, or keep it closed and replace
  both GPL dependencies?
- If an on-prem edition is ever wanted: publish the server, split it behind a
  hosted API, or keep `shakmaty` out of that one build?

Worth a lawyer's half hour before launch. Not before then.
