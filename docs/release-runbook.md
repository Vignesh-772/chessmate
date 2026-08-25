# Release runbook

## Before every release

1. `cargo test --workspace --all-targets && cargo clippy --workspace --all-targets -- -D warnings`
2. `cargo deny check licenses bans sources`
3. `cd app && flutter analyze && flutter test`
4. `flutter test integration_test/stockfish_test.dart -d <android>` and again on iOS.
   The native engine can only be verified on a device.
5. Rehearse a forced update and a kill switch **on a real device** before
   shipping. Both are the kind of thing that works everywhere except production.

## The version floor: the step everybody skips

**Never raise `min_supported_build` above the build currently in App Review.**

The reviewer launches the build, hits the force-update wall, cannot get past it,
and rejects the app as non-functional. It costs a full review cycle and it is a
genuinely common rejection.

The order is always:

1. Ship the new build.
2. Wait until it is **live in both stores**.
3. *Then* raise `min_supported_build`.

Raising the floor is a config change, not a deploy, so there is never a reason
to do it early "while you remember".

## iOS

The engine plugin is CocoaPods-only. The machine building it needs:

```sh
flutter config --no-enable-swift-package-manager
```

Without it the pod installs, is never linked, and **the app builds successfully
with no engine inside** — a silent failure, not a loud one. CI sets this; a new
developer machine will not have it. See ADR 0007.

## After changing anything in packages/chessmate_engine/src

```sh
cd packages/chessmate_engine && tool/generate_ios_sources.sh
```

`ios/Classes` holds generated stubs. A stale one means iOS silently compiles the
wrong set of files.

## Regenerating derived content

```sh
python3 tools/generate_sounds.py                 # assets/sounds
cd app && dart run tool/generate_puzzles.dart    # assets/puzzles.json
cargo run -p chess-core --example gen_corpus     # conformance/corpus.json
```

Author the inputs, generate the expectations. Never hand-write an expectation.

## Config changes

`app_config` is a single row. `store::save_config` bumps its version, which
changes the ETag and pushes every client on their next poll. Clients fail open,
so a bad config is recoverable by writing a good one — but a config that locks
people out cannot be fixed by config, which is why the floors start at zero and
the client's compiled-in fallback lets everybody in.
