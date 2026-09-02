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

## Update prompts: which flow a player gets

The app asks Play to run its own update flow. Play is the delivery mechanism;
the config document decides how hard to push, so both flows are switched from
one place with no release. `urgencyFor` in `app/lib/features/update/play_update.dart`
is the whole decision:

| Config | Player sees |
| --- | --- |
| `build < min_supported_build` | **Immediate** — Play owns the screen until it installs. Also the blocking screen, if Play cannot help. |
| `update.mode = forced` | **Immediate**. |
| `update.mode = optional` | **Flexible** — downloads in the background, then a dismissible "ready to install" strip. Subject to `max_nags` and `nag_interval_hours`. |
| `update.mode = none` | Nothing. |

Two things have to be true before `optional` does anything at all:

- `latest_build.android` must be **higher than the build the player is on**.
  Otherwise everybody on the newest build is nagged to install the newest
  build, which teaches people to ignore the prompt. Set it as part of shipping.
- Play must actually have the newer build on a track that account is on.
  Nothing happens on a sideloaded build, a CI artifact, or a debug build —
  `checkForUpdate` reports nothing and the app carries on. This is why the
  blocking screen stays as the backstop and is the half that enforces.

`forced` ignores the nag budget. The budget exists to stop us pestering
somebody about a version they can perfectly well keep using, and that reasoning
does not apply when they cannot.

### Changing it

The document is replaced whole — a partial edit to one carrying the floors is
how you reset them by accident. From the API host, so `ADMIN_TOKEN` never
leaves it:

```sh
aws ssm start-session --target <instance-id> --region ap-south-1
sudo -i; cd /opt/chessmate; set -a; . ./.env; set +a

API=https://api.chessmate.vickyapp.in
curl -sS "$API/v1/app-config" -o /tmp/cfg.json

# Pick ONE of these, then PUT.
python3 - <<'EOF'
import json
d = json.load(open('/tmp/cfg.json'))

# Flexible prompt for anything older than build 68:
d['update']['mode'] = 'optional'
d['latest_build']['android'] = 68

# ...or force it (only once the new build is LIVE — see the floor section):
# d['update']['mode'] = 'forced'

# ...or stop prompting:
# d['update']['mode'] = 'none'

json.dump(d, open('/tmp/cfg-new.json', 'w'))
EOF

curl -sS -X PUT "$API/v1/app-config" -H 'content-type: application/json' \
  -H "x-admin-token: $ADMIN_TOKEN" --data @/tmp/cfg-new.json | python3 -m json.tool
```

`update.title` and `update.body` set the wording on the blocking screen. They do
not reach Play's own dialogs — Play writes those itself from the store listing,
and there is no API to change them.
