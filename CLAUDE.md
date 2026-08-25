# ChessMate — working notes

Read `docs/adr/` before changing architecture. Each ADR records what was decided,
why, and — importantly — what would make us reverse it.

## Shape of the system

The server is **authoritative**. It validates every move against its own board,
owns both clocks, and decides every result. The Flutter client runs its own
chess rules (`dartchess`) purely to draw legal-move affordances and to send
moves optimistically. Never move a decision from the server to the client to
make something feel faster — render optimistically and reconcile instead.

## Non-obvious constraints

- **`chess-core` never reads the wall clock.** Every clock operation takes an
  explicit `now_ms` from the caller. That is what makes flag-fall deterministic
  and unit-testable. Do not add `Instant::now()` inside it.
- **`cargo deny` uses an allow-list, not a deny-list.** Adding a dependency with
  an unlisted licence fails CI by design — look up what the licence actually is
  before adding it to `deny.toml`. Note `BSL-1.0` is the permissive *Boost*
  licence; the restrictive Business Source Licence is `BUSL-1.1`. Never allow
  AGPL: see ADR 0005.
- **The server binary is never distributed.** That is the entire basis for
  keeping it proprietary while it links GPL code. If anyone asks for a build —
  including contributors who want something to run the client against — the
  answer is the `dev-stub` crate, not this server.
- **Two chess implementations exist on purpose** (ADR 0003). A conformance
  corpus keeps them honest; if you touch rules behaviour, extend the corpus.

## Conventions

- Tests state the rule they protect in the test name, and carry a message
  explaining the failure. `assert_eq!(a, b)` with no message is a worse test.
- Errors are typed (`thiserror`) and never stringly. WebSocket disconnects use
  the typed close codes in `protocol::close_code` so the client can distinguish
  "update required" from "session expired" from "network died".
- Comments explain *why*, not *what*. The code already says what.

## Commands

```sh
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check licenses bans sources
docker compose -f infra/docker-compose.yml up -d
```

Installed via Homebrew: Flutter 3.47 (`/opt/homebrew/share/flutter/bin`, already
on PATH), Rust 1.95 pinned by `rust-toolchain.toml`.
