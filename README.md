# ChessMate

Cross-platform chess for Android and iOS: online multiplayer with an
authoritative server, in-game voice, platform account linking, and an offline
computer opponent with eight difficulty levels.

**Status: Phase 0 — foundations.** The server boots, talks to Postgres and
Valkey, and the chess rules engine is under test. There is no client yet.

## Layout

| Path | What it is |
|---|---|
| `crates/chess-core` | Authoritative rules, game state, clock arithmetic |
| `crates/protocol` | WebSocket message types shared by server and dev-stub |
| `crates/server` | Axum service: REST + (later) WebSocket gateway |
| `app/` | Flutter client *(Phase 1)* |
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
```

`cargo deny` is not optional tidiness. It is an **allow-list** that keeps AGPL
out of the server's dependency tree; see
[ADR 0005](docs/adr/0005-licensing-posture.md) for why that specific licence is
the one that matters.

## Toolchain

Rust 1.95 (pinned in `rust-toolchain.toml`), Flutter 3.47 / Dart 3.13,
Docker for local services.
