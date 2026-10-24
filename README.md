# ChessMate

Cross-platform chess for Android and iOS: online multiplayer with an
authoritative server, in-game voice, platform account linking, an offline
computer opponent with eight difficulty levels, and a coach that grades each
move as you play and shows what was best when you ask.

## Where this is

| Phase | State |
|---|---|
| 0 Foundations | done |
| 1 Board, rules, first playable | done |
| 2 Offline engine, difficulty ladder | done — Stockfish 11 embedded on both platforms |
| 3 Interaction, review, puzzles, accessibility | done except a licensed piece set |
| 4 Backend, identity, config layer | done |
| 5 Online multiplayer | done — two clients play a rated game end to end |
| 6 Voice | server done; real audio needs a LiveKit account |
| 7 Platform services | Google sign-in done, pending console setup; Play Games and Game Center still **blocked** |
| 8 Hardening and submission | partly — runbook and gates in place; submission needs store accounts |
| 9 Coach | done — grades every move live on Stockfish against the computer or a friend, reveals the best move on request, offline boards only |

### What is genuinely blocked, and on what

- **Real voice audio** needs a LiveKit project (API key and secret). Token
  minting, the age rules, the kill switch and the whole moderation model are
  implemented and tested; that two humans can hear each other is not.
- **Google sign-in** is implemented on both sides and needs only console
  configuration: OAuth clients, and the signing certificates registered against
  them. `docs/google-sign-in.md` is the whole procedure. Until
  `GOOGLE_CLIENT_IDS` is set the server answers `unknown_provider` and the app
  says so rather than opening a chooser that cannot succeed.
- **Sign in with Apple** sits beside Google on iOS, because App Review requires
  it (guideline 4.8). The server needs `APPLE_CLIENT_IDS` set to the bundle id,
  `in.vickapp.chessmate`; until then the Apple button is answered with
  `unknown_provider`.
- **Play Games and Game Center** need a Google Play Console account with Play
  Games Services configured and App Store Connect with Game Center enabled, plus
  real OAuth client ids. The OIDC verifier is written and tested against a
  throwaway key pair, but neither platform is wired to it: `Verifiers::verify`
  has no `play_games` branch, and Play Games could not use this one anyway — it
  issues a one-time server auth code rather than an id token.
- **Store submission** needs both developer accounts, signing certificates and a
  registered bundle id.

Everything not on that list is done and verified.

## Layout

| Path | What it is |
|---|---|
| `crates/chess-core` | Authoritative rules, game state, clock arithmetic |
| `crates/protocol` | WebSocket message types shared by server and dev-stub |
| `crates/server` | Axum service: REST + (later) WebSocket gateway |
| `app/` | Flutter client: board, difficulty ladder, review, hot-seat, PGN |
| `packages/chessmate_engine` | Vendored Stockfish 11 + UCI bridge, as an FFI plugin |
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

### Generated content

Two things in this repository are derived rather than written, and both follow
the same rule: **author the inputs, generate the expectations.**

```sh
python3 tools/generate_sounds.py             # assets/sounds/*.wav
cd app && dart run tool/generate_puzzles.dart  # assets/puzzles.json
```

Sounds are synthesised so the repository carries no third-party audio. Puzzle
solutions come from the engine, and a position is only accepted as a puzzle if
one move is at least 250 centipawns better than every alternative — otherwise it
is a position, not a puzzle, and marking a reasonable move wrong is the fastest
way to lose a player's trust. One authored position is currently rejected by
that rule, which is the rule working.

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

## iOS setup — one required step

```sh
flutter config --no-enable-swift-package-manager
```

The engine plugin is CocoaPods only. With Swift Package Manager enabled the pod
installs but is never linked, and **the app builds cleanly with no engine in
it** — which is a far worse failure than a build error. This is a
developer-machine setting the repository cannot carry, so CI sets it too.
Details, and the follow-up to adopt SPM, are in
[ADR 0007](docs/adr/0007-stockfish-11.md).

## Running the engine tests on a device

The UCI protocol is covered by host tests. The native library can only be
verified on a real device or simulator:

```sh
flutter test integration_test/stockfish_test.dart -d <device>
```

## Toolchain

Rust 1.95 (pinned in `rust-toolchain.toml`), Flutter 3.47 / Dart 3.13,
Docker for local services.
