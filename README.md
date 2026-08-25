# ChessMate

Cross-platform chess for Android and iOS: online multiplayer with an
authoritative server, in-game voice, platform account linking, and an offline
computer opponent with eight difficulty levels.

**Status: Phase 1 — first playable.** Two people can play a full legal game of
chess on one device and copy the PGN out. The server boots and talks to Postgres
and Valkey. No engine and no network play yet.

## Layout

| Path | What it is |
|---|---|
| `crates/chess-core` | Authoritative rules, game state, clock arithmetic |
| `crates/protocol` | WebSocket message types shared by server and dev-stub |
| `crates/server` | Axum service: REST + (later) WebSocket gateway |
| `app/` | Flutter client: board, both input styles, hot-seat play |
| `conformance/` | Shared corpus holding both rules engines to the same answers |
| `infra/` | Local Postgres + Valkey |
| `docs/adr/` | Why things are the way they are. Read these first. |

## Quickstart

```sh
docker compose -f infra/docker-compose.yml up -d   # Postgres + Valkey
cargo run -p server                                # http://localhost:8080
curl -s localhost:8080/health | jq
```

`/health` returns `200 ok` when both dependencies answer and `503 degraded`
when either does not, naming which one. The server boots either way — "is the
process up" and "is the database reachable" are separate questions, and the
first time one fails in production you will want them separated.

## Checks

```sh
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo deny check licenses bans sources

cd app && flutter analyze && flutter test
```

### The conformance corpus

The client and server run different chess libraries — `dartchess` and
`shakmaty` — for the reasons in [ADR 0003](docs/adr/0003-two-chess-implementations.md).
`conformance/` is what stops them drifting: hand-picked positions (en passant
that would expose the king, castling through check, double check, promotion,
kiwipete) with expectations generated from the server's implementation, checked
from both languages.

```sh
cargo run -p chess-core --example gen_corpus   # regenerate after a rules change
```

Add positions to `conformance/positions.json`, never expectations by hand — a
test fails if the two files fall out of step.

`cargo deny` is not optional tidiness. It is an **allow-list** that keeps AGPL
out of the server's dependency tree; see
[ADR 0005](docs/adr/0005-licensing-posture.md) for why that specific licence is
the one that matters.

## Toolchain

Rust 1.95 (pinned in `rust-toolchain.toml`), Flutter 3.47 / Dart 3.13,
Docker for local services.
