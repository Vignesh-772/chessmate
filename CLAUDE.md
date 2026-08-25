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
- **Two chess implementations exist on purpose** (ADR 0003). `conformance/`
  keeps them honest. Add positions to `positions.json` and regenerate with
  `cargo run -p chess-core --example gen_corpus`; never hand-write expectations.
- **`onPanStart` does not report where the finger went down.** It reports where
  the gesture recogniser accepted the drag, after the touch slop is consumed —
  often the neighbouring square. `ChessBoard` records the origin in `onPanDown`
  and the drop point from `DragEndDetails.localPosition`. Both are load-bearing;
  `widget_test.dart` guards them.
- **dartchess exports `File`** (the a-h board file), which shadows `dart:io`'s
  `File`. Import `dart:io` with a prefix in any file that uses both.
- **dartchess reports castling as the rook square** (`e1h1`), Chess960-style.
  shakmaty's Standard mode emits `e1g1`. Normalise before comparing them.

- **The engine is swappable on purpose** (ADR 0006). Nothing above
  `EngineAdapter` may reach past it — no `DartEngine` imports in UI code. Native
  Stockfish arrives as another implementation.
- **Strength comes from three levers, not one**: search limits, blunder rate,
  and a damage cap on deliberate mistakes. Change them together or a level stops
  making sense. A forced mate is never thrown away at any level.
- **`flutter_test` runs `Future.delayed` on a fake clock.** Work in a real
  isolate finishes on real time, but any delay created inside the test only
  fires when a pump advances the fake clock — so `pump()` with no duration will
  hang forever waiting for it. Wait inside `runAsync`, pump outside it, and pump
  *with* a duration.
- **`pumpAndSettle` never settles while an indeterminate progress indicator is
  on screen.** It schedules frames forever. Poll for a condition instead.

- **Stockfish is one engine per process** (ADR 0007). Its thread pool and
  transposition table are globals, so `StockfishEngine()` returns a singleton
  and `dispose()` is a no-op. `terminate()` is terminal — nothing restarts after
  it. Use `stop()` to abandon a search.
- **The native build is C++14, not 17.** Stockfish 11 defines its own `clamp()`.
  Do not "modernise" it, and do not patch the vendored sources — a version bump
  should stay a clean re-copy.
- **`packages/chessmate_engine/ios/Classes` is generated.** CocoaPods cannot glob
  outside the pod root and does not follow symlinks (Ruby's `Dir.glob` does,
  which makes a broken podspec look fine). Run
  `tool/generate_ios_sources.sh` after touching anything in `src/`.
- **iOS requires `flutter config --no-enable-swift-package-manager`.** Without it
  the pod installs, is never linked, and the app builds *successfully* with no
  engine inside. Silent, not loud.

- **Move quality is graded on winning chances, not centipawns.** Losing 200
  centipawns from level is a blunder; losing the same 200 from +900 is nothing.
  Grading on raw loss calls both a blunder, which is the feedback that makes
  review screens feel wrong. See `move_quality.dart`.
- **Decorative widgets must be excluded from semantics.** The board's pieces are
  Unicode glyphs in `Text`, drawn twice each for the outline; before they were
  wrapped in `ExcludeSemantics` the board's accessibility label was "Chess
  board" followed by 128 piece characters. Any glyph, icon or spacer that a
  screen reader should not read needs the same treatment.

- **Puzzle solutions are generated, never hand-written** (`tool/generate_puzzles.dart`),
  and a position is rejected unless one move is clearly best. Same rule as the
  conformance corpus: author the inputs, generate the expectations.
- **Sound is decoration and fails silently.** `Sounds` swallows every error,
  including the unregistered platform channel in every widget test. Audio must
  never turn into a move that did not happen.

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
