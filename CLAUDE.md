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
- **The iOS app ships from team `J52ZSQ2DD2` (Vignesh S).** The project once
  carried `7R77RY245J`, an unrelated organisation's team that this machine also
  has certificates for — Xcode signs happily with either, so a wrong team is
  not an error until App Store Connect cannot find the app. The app is
  iPhone-only (`TARGETED_DEVICE_FAMILY = 1`) so a release needs no iPad
  screenshots; adding iPad later is allowed, removing it after release is not.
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

- **The default piece set is drawn for screens, not for a table.** The Staunton
  image sets (`walnut`, `graphite`) are realistic, and at the forty-odd pixels a
  phone gives a square, realism is the problem: king, queen and bishop are the
  same tapering column. `classic` is Colin Burnett's CC BY-SA set, rasterised
  from `tools/pieces/classic/*.svg` by `tools/rasterize_pieces.py` — edit the
  SVGs and regenerate, never the PNGs. The script renders through headless
  Chrome; the SVGs carry no `viewBox`, so it adds one, or the art stays at 45px.

- **The app icon is the board's king.** `kingPiece()` in `clay_piece.dart` is
  one path shared by the piece and the mark (ADR 0010), so restyling the king
  restyles the icon. Do not redraw a second king for branding. The king is
  there for the name — ChessMate is checkmate — and it costs real geometry: it
  fills 61% of a square icon's width where a knight's head fills 92%. ADR 0010
  records the trade and what would reverse it.
- **Android 13 themed icons tint the adaptive foreground flat.** Any mark whose
  parts are told apart by colour rather than shape fuses into a blob there and
  nowhere else. The candidate sheet's monochrome row is that check; the
  monogram this replaced passed every other row.
- **`flutter_test` draws text in a placeholder font.** Every glyph is a solid
  rectangle, which is why labels in the golden sheets are white bars. Goldens
  can judge shape and colour but never type — a wordmark cannot be reviewed
  this way without loading a real font into the test.

- **Apple sends the person's name once, ever.** Not in the id token, not on a
  later sign-in — only to the app, on the first authorisation. The app sends it
  as `display_name` on *both* exchanges, because the age-gated retry is the one
  that creates the account. Apple is iOS-only and is offered wherever Google is
  (sign-in sheet and profile linking): offering Google without it is an App
  Review rejection. The server reads `APPLE_CLIENT_IDS`, which is the bundle id
  (chess's only: carrom's Apple sign-in has its own `CARROM_APPLE_*`).
- **Google and Apple sign-ins join on a verified email, nothing weaker.** A new
  Google or Apple identity whose issuer verified its address joins the one
  account already holding that address (`identities.verified_email`, migration
  0011) instead of making a second. Apple relay addresses never match, and the
  email provider's addresses never take part: nothing verifies them, so a
  password account made with somebody else's address could otherwise claim
  their Google sign-in. Two existing accounts sharing an address are left alone.
  This is chess's rule, not the platform's: each app names its own
  `accounts::EmailJoining` when it builds its `Accounts` (chess `Verified`,
  carrom `Never`), and the verifiers only report the address. A joining
  identity skips the age gate (its account answered it), so the join is
  decided in `Accounts::admit`, before the gate. `migrations_carrom/0012`
  copies the column to keep `identities` chess's shape; carrom never fills it.
- **iOS push needs an APNs key in Firebase, not just the entitlement.**
  `Runner.entitlements` carries `aps-environment` and the App ID has the
  capability, but FCM cannot reach an iPhone until an APNs auth key is uploaded
  under Firebase → Project settings → Cloud Messaging. Without it `getToken()`
  succeeds and nothing ever arrives.
- **A Google id token's audience is the *web* client id on Android**, and the
  *iOS* client id on iOS. So `GOOGLE_CLIENT_IDS` is a list, and configuring one
  entry makes sign-in work on one platform and fail on the other with
  `WrongAudience` — a failure that names neither the audience nor the platform.
  The app passes the web id as `serverClientId`; without it the SDK
  authenticates happily and simply returns no token.
- **Play re-signs the app, so its signing key needs its own SHA-1 registered.**
  The release workflow uploads an `.aab` and Play App Signing swaps the upload
  key for Google's own. Registering only the upload key gives you sign-in that
  works in debug, works in CI artifacts, and fails for every person who installs
  from the store. See `docs/google-sign-in.md`.
- **Google rotates its signing keys.** `OidcVerifier` holds them behind a lock
  and `refresh_forever` refetches hourly. A set fetched once at boot works for
  days and then rejects every real token as `UnknownKey`, with no deploy in
  between and nothing in the logs pointing at rotation.

- **Puzzle solutions are generated, never hand-written** (`tool/generate_puzzles.dart`),
  and a position is rejected unless one move is clearly best. Same rule as the
  conformance corpus: author the inputs, generate the expectations.
- **A phone speaker reproduces almost nothing below 500 Hz.** The first move
  sound was a 180 Hz thock: fine on monitors, silence on a handset, and it read
  as "there is no move sound". The move and capture clips are built around a
  resonant knock at 1-2 kHz for that reason; regenerate with
  `tools/generate_sounds.py` and check the band split before trusting your
  ears on a laptop. `Sounds` uses `PlayerMode.lowLatency` so the clip lands
  while the piece is still moving.
- **Sound is decoration and fails silently.** `Sounds` swallows every error,
  including the unregistered platform channel in every widget test. Audio must
  never turn into a move that did not happen.
- **The coach grades after the move, never before, reveals the better move
  only when asked, and never sends `stop`.** `Coach` (`app/lib/features/
  training/`) grades what was played on the computer and hot-seat boards and
  shows what was best behind a "Show best move" tap, as a dashed arrow with a
  ghost piece — a solid arrow reads as "play this" and was copied. It must
  never be attached to the online board, where it is cheating. It grades
  from the same `GameAnalyser.assess` the review screen uses, so a move
  cannot be "Good" live and "Inaccuracy" afterwards. It runs on Stockfish
  wherever that exists (`EngineProvider.forCoach`): the Dart search reaches
  depth 4 in live-game time, which is level 3, and a coach weaker than the
  opponent is worse than none. At levels 7–8 that engine is the opponent's
  (one per process, ADR 0007): Stockfish queues searches, so sharing is
  fine, but a `stop()` from the coach would abort the opponent's think.
  Pending grades are a queue, not a slot: at level 1 the computer replies
  inside the coach's search, and a slot would grade the player's move only
  when the opponent was slow.
- **`pumpAndSettle` stops when frames stop, not when timers fire.** A page
  whose end-of-game controls animate for longer can push settling past the
  result sheet's 700 ms delay, so a test that asserts the sheet is *not* yet
  open — or counts a line the sheet repeats — breaks when a button is added.
  Assert on what the page shows, and test the sheet's timing in its own test.

- **There is one flag system, and it is `Feature`.** Every switch is
  `flag_<feature>` in Remote Config, read by the *server* and served through
  `/v1/app-config`; `Feature`/`knownFeatures` and `flag::ALL` are the same list
  in two languages, and `feature_flags_test.dart` is what keeps them the same.
  `FirebaseServices` deliberately has no `flag()`: the eval bar once read its
  switch straight off on-device Remote Config, which meant a second parameter
  naming, a second staleness window, and — on a device with no Play Services —
  a switch that answered "on" to everything. A flag that is in the list but
  wired to nothing is worse than no flag: it reports success and changes
  nothing. Wire it or delete it.
- **Local storage is the source of truth for offline games, and the games list
  works with no account.** `GameStore` records every computer and hot-seat
  game; `allGames()` merges the server's copy on top of it, keyed by the id
  this device chose, and `HistoryEntry.fromLocal` mirrors the server's history
  query exactly so a game does not change how it reads on the day it syncs.

- **This server serves two apps** (ADR 0011). Chess answers at `/v1` and
  `/chess/v1`, which are one route table nested twice, and carrom answers at
  `/carrom/v1`. Every session token carries `aud`, and each app signs with its
  own secret. A chess token with no `aud` is pre-platform and still means
  chess. Never share a table between the two databases. The platform tables
  in `migrations_carrom/0001` must match chess's column for column, and
  `carrom_db_test` fails until a chess change to them is copied across.
- **`jsonwebtoken` rejects any token with an `aud` unless the audience is
  configured.** `Jwt::verify_access` turns that check off and compares `aud`
  itself. Otherwise the pre-platform, audience-less chess tokens and the new
  ones cannot both be accepted.
- **sqlx 0.9 refuses SQL built at runtime.** `query(&format!(..))` does not
  compile. Build `'static` SQL with `concat!` (see `carrom/store.rs`'s
  `room_columns!`), or wrap a vetted string in `sqlx::AssertSqlSafe`.
- **Carrom money moves only by ledger insert.** A trigger applies each entry
  to `wallets`, and the wallet's CHECKs refuse overdrafts, so never `update
  wallets` directly. Every entry needs a unique `idempotency_key`. A
  client-chosen key must be prefixed with the user id first.
- **The carrom hub is pure and keyed by connection id.** It never reads a
  clock or awaits. Anything that needs the database leaves it as
  `Out::Effect` and comes back as an event. Both gateways tag each socket
  with its own id. A late teardown of a replaced socket must never
  unregister its successor (`chess_reconnect_test` guards chess's).
- **Axum middleware must not hold a borrow of the request across an
  `.await`.** `Body` is not `Sync`, and the resulting "FromFn is not a
  Service" error does not say that. Copy what you need out of the request
  first.
- **Carrom progression locks the player's `progress` row first** (`carrom/
  progress.rs`), then writes the ledger, which locks the wallet. Keep that
  order, and lock several players' rows sorted by id, or two requests will
  deadlock. The row is made on first use: a test that edits it directly must
  read `/progress` first, or its `update` touches nothing.
- **Progression grants are ledger entries, including ones worth no money.**
  Their key is api.md's with the account inserted (`levelup:{user}:{L}`),
  and the progression reasons may post zero coins and cards. Anything that
  lists the ledger as coin history filters those out.
- **A carrom game won by a quit is void.** A quit is a seat that left
  before its 3rd strike (`SeatStats::left`); when every loser quit, the
  winners get nothing, not even win coins (`progress::is_void`, checked in
  `live::settle`). A socket test that wants a paid win must have the loser
  strike first (`strike_until` in `carrom_ws_test`).
- **What a carrom match pays is its `MatchKind`, never `room_id`** (owner,
  21 October 2026). Only quick match pays anything. A friendly room's match,
  and a tournament's, is recorded and its `match_results` rows are written
  empty, so a late `game_over` and a second settlement
  find nothing to pay. The room's scoreboard lives in the hub and still
  counts it. A tournament is played in a room too, which is why `room_id`
  cannot be the test.
- **A room card is charged under the id of the match it pays for**
  (`room:{room}:match:{match}`). The hub mints that id and keeps it on the
  lobby until a match starts with it. Never key a charge on a count kept in
  the hub: the count restarts at 0 with the server, so the next game
  replays a key that was already paid and starts free. Anything that can
  refuse a start belongs in `why_not_start`, which runs before the charge,
  and `playable` is the one rule for player counts. A `room_start` mode is
  for that game only: it waits on the lobby (`start_mode`) through the
  charge and is cleared when the game starts.
- **A tournament room runs many matches; `room_in_play` is a friendly's.**
  A tournament's card is keyed `room:{room}:tournament:{id}`, the id minted
  at `room_start` and kept until a tournament starts with it, like a
  friendly's pending match (`PendingCup`). The ledger replays a key whoever
  posts it, so an id is reused only by the host it was minted for or once
  its card is known paid; otherwise a new host would be charged to the old
  one. `why_not_cup` is its `why_not_start`, asked
  before the charge and again after. Membership changes reach the bracket
  only through `cup_member_left`, from every place a member is taken out of
  a lobby (`sync_room`'s diff, a move to another lobby, `evict_other_rules`),
  so `sync_room` takes `now`. Tournament messages go only to sockets that
  named `features=tournaments` (`hub::Features`); the rules version cannot
  say which screens an app has.
- **The `tournaments` flag must be written `false` in the live document
  before this server deploys.** Unknown flags are on, and the live document
  predates the flag. A fresh document writes it false (`flag::OFF_BY_DEFAULT`).
- **A restart abandons running tournaments and refunds their cards**
  (`tournaments::end_interrupted`, called in `main` before serving). A second
  instance booting against the same database ends the first's: deploys wait
  until `GET /admin/rooms` says `tournaments_running: 0`.
- **Building with `CARGO_PROFILE_DEV_DEBUG=0` on this Mac needs
  `CARGO_PROFILE_DEV_STRIP=none` too.** Cargo strips when debug info is off,
  and the stripped proc-macro dylibs fail to load ("mis-aligned LINKEDIT
  string pool"), which surfaces as sqlx missing its derives.
- **`carrom-core` is a path dependency on `../carrom-guys/core-rs`.** Its
  `wire.rs` is mirrored by the Unity client, so change it there, never by
  redefining its types here.
- **Carrom plays every rules version still in players' hands, each on its
  own core** (carrom-guys ADR 0006; owner, 21 October 2026: old apps must
  keep working). `carrom-core-v1` (`../carrom-guys/core-rs-v1/core-rs`) is
  rules 1, frozen; `carrom-core` is the newest. Every match, quick-match
  queue, room and Journey claim belongs to one version, and an app that
  names none plays 1. Only `carrom/versions.rs` names a core other than
  `carrom-core`: deal through `Rules::deal`, play through `Table`, replay
  claims through `Rules::replay_stage`, and count players with
  `Rules::supports`, never `== 2 || == 4` (rules 1 has no three-player
  game; rules 2 deals 3 in Freestyle only). Messages are written with
  `carrom-core`'s types and a frozen core's values cross through their JSON,
  which `a_rules_one_game_reads_the_same_in_the_newest_types` guards. Tests
  must never depend on two versions playing a shot alike or apart: check
  each against its own crate and assert which crate played by its
  `RULES_VERSION` (`Table::played_by`, a claim's `rules`). The image needs
  `core-rs-v1/` copied too (`infra/carrom/ship.sh`).
- **A match speaks only to sockets of its own version** (`present`). An app
  updated mid-game reconnects on another version: it gets
  `rules_mismatch` instead of `state_resume`, its seat stays away until the
  grace forfeits it, and nothing of the match is sent to it. A lobby member
  on another version leaves the room through `Effect::LeaveRoom`, at
  connect, at sync, or when the room's game they sat in ends.
- **Carrom's server config is its database, never Remote Config** (owner's
  call, 4 October 2026). Remote Config is the app's, for settings only the
  app uses. The rules the server plays by are edited on the admin dashboard
  (`/carrom/v1/admin/config`), which refuses a save from a stale version.
- **A Play Games server auth code redeems once, at Google.** A first sign-in
  spends it before learning the account is new, so the `age_bracket_required`
  answer remembers the player for the retry (`PlayGames::await_age`). Any
  other retry needs a fresh code from the app.
- **Google's token endpoint answers 400 for our mistakes too.** Only
  `invalid_grant` is the player's code. `unauthorized_client`,
  `invalid_request` and the like mean this server is misconfigured, so
  `play_games.rs` classifies by the `error` field, not the status. Google's
  body goes to the log and never into a client's `message`.
- **Carrom accounts are linked, never merged** (carrom-guys ADR 0008).
  Only a link-code redeem moves an identity, and only off an account with
  no progress (`carrom::account::attach` with `may_move`); `/auth/link`
  still answers `identity_taken`. Carrom's `/auth/exchange` answers `410
  account_deleted` for an account waiting to be deleted unless the request
  says `restore` (absent: false for `device`, true otherwise), so a linked
  phone's launch cannot undo a deletion made on another. Chess restores on
  every sign-in: `exchange_verified` passes true, carrom calls
  `exchange_restoring`.
- **Sign in with Apple is not in carrom's `Verifiers`.** They would take an
  Apple token without its nonce. The nonce is spent only by a request that
  succeeds, so every refusal that leaves it good for a retry (the age gate,
  410, `identity_taken`) is answered first (`Accounts::admit`) and the spend
  comes just before the session or the link.
- **Lock a carrom account's `users` row before its `link_codes`, and `for
  no key update`.** Every insert that names the account (an event, a code, a
  refresh token) takes a key-share lock on that row, so a `for update` there
  deadlocks with a code being cancelled. Judging a guess holds the code's row
  first and then only takes key-share on the account (its lock event), which
  `no key update` never waits for.
- **A link-code guess is counted before it is judged** (`Limits::admit`) and
  handed back if right. Counting only after the database said "wrong" lets a
  burst sent at once pass every limit, the server-wide one included, which is
  what bounds guessing a six-character code.
- **AdMob signs the percent-decoded query, and signs every publisher's
  callbacks with the same keys.** `SsvVerifier` follows Tink's
  `RewardedAdsVerifier` (`java.net.URI#getQuery`). It reads `ad_unit`,
  `custom_data` and `transaction_id` from the signed content, never from
  the URL again. It credits only `ads.rewarded_ad_units`; an empty list
  credits any unit and logs a warning. A ticket's `expires_at` ends both
  its place in the daily cap and its redemption.

## Working in this repo

Several people work on this codebase at once, often in the same checkout.

- **Branch from `main` for each change and open a PR into `main`.** Do not
  commit on `main` directly.
- **Commit only the files your change touches.** A `git status` here will
  usually show other people's in-progress work. Do not sweep it into your
  commit; if a file you need is mid-edit by someone else, re-apply your
  change onto `origin/main`'s version in a separate worktree
  (`git worktree add ../pr origin/main`) rather than committing theirs.
- **Before opening a PR**, run `cd app && flutter analyze && flutter test`
  for app changes, and the Rust checks under Commands for anything in
  `crates/`. All of it must pass; a test you had to weaken needs a comment
  saying why.
- **New behaviour ships with tests** that state the rule they protect (see
  Conventions), and any non-obvious constraint you hit goes in this file.
- **Adding a board?** Decide explicitly whether it gets the coach and the eval
  bar. Both are offline-only affordances; the online board gets neither
  without a fairness argument written down.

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
