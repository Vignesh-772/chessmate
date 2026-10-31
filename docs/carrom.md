# Carrom Guys on the platform server

The ChessMate server also serves Carrom Guys under `/carrom/v1`. The design,
and what would reverse it, is in [ADR 0011](adr/0011-multi-app-server.md). The
contract with the Unity client is `docs/api.md` in the carrom-guys repository.
The WebSocket types are `carrom-core`'s `wire.rs`.

## Run it locally

The server links `carrom-core` by path, so the carrom-guys repository must sit
next to this one: `../carrom-guys/core-rs`.

```sh
docker compose -f infra/docker-compose.yml up -d postgres   # add valkey unless something already serves :6379
cargo run -p server                                          # listens on 0.0.0.0:8080
```

On boot the server creates the `carrom` database if it is missing and applies
`crates/server/migrations_carrom/`. Check it:

```sh
curl localhost:8080/carrom/v1/health       # carrom's database
curl localhost:8080/carrom/v1/app-config   # the served config document
```

From the Unity editor, point the client at `http://localhost:8080/carrom/v1`
and `ws://localhost:8080/carrom/v1/ws`. From an Android emulator use
`10.0.2.2` instead of `localhost`. From a phone, use the machine's LAN address.

## Environment

| Variable | Default | Meaning |
|---|---|---|
| `BIND` | `0.0.0.0:8080` | Listen address, shared with chess |
| `DATABASE_URL_CARROM` | `postgres://chessmate:chessmate@localhost:5432/carrom` | Carrom's own database. It is created if missing when the role may create databases. |
| `JWT_SECRET_CARROM` | development secret, with a warning | Signs carrom sessions. Must differ from `JWT_SECRET` in production. |
| `CARROM_GOOGLE_CLIENT_IDS` | unset, which disables Google sign-in | Comma-separated. List both the web and iOS client ids (see CLAUDE.md). |
| `CARROM_PLAY_GAMES_CLIENT_ID`, `CARROM_PLAY_GAMES_CLIENT_SECRET` | unset, which disables Play Games sign-in | The carrom-guys project's web OAuth client, the one the app passes to `requestServerSideAccess`. |
| `CARROM_PLAY_GAMES_TOKEN_URL`, `CARROM_PLAY_GAMES_PLAYER_URL` | Google's | Only to point Play Games sign-in at a local stand-in. |
| `CARROM_APPLE_AUDIENCES` | unset, which disables Sign in with Apple | Comma-separated audiences of Apple identity tokens: the bundle id `in.vickyapp.carromguys`. Setting it adds `apple` to `auth_providers`. |
| `CARROM_APPLE_TEAM_ID`, `CARROM_APPLE_KEY_ID`, `CARROM_APPLE_PRIVATE_KEY` | unset, which means Apple's tokens are never traded or revoked (a warning at boot) | The team's Sign in with Apple key: the team id, the key's id, and the `.p8` file's contents (real newlines or `\n`). Apple requires its tokens revoked when an account is deleted; this is what does it. Never commit the key. |
| `CARROM_APPLE_KEYS_URL`, `CARROM_APPLE_TOKEN_URL`, `CARROM_APPLE_REVOKE_URL` | Apple's | Only to point Sign in with Apple at a local stand-in. |
| `ADMIN_TOKEN` | unset, which makes config read-only | Shared with chess. Enables `PUT /carrom/v1/app-config` and the admin API. |
| `CARROM_ADMIN_ORIGINS` | `https://carrom-guys-admin.web.app,https://carrom-guys-admin.firebaseapp.com` | Comma-separated origins the hosted admin dashboard may call `/carrom/v1/admin/*` from. A `*` is refused. The first is where `GET /carrom/v1/admin` redirects. |
| `CARROM_LIVEKIT_URL`, `CARROM_LIVEKIT_API_KEY`, `CARROM_LIVEKIT_API_SECRET` | unset, which disables voice | Friendly-room voice. Today they hold ChessMate's LiveKit project; carrom's rooms are named `carrom-room-{id}`, so the two apps never meet. |
| `STORE_MODE` | `fake` | `fake` accepts only purchase tokens starting `test-`. `play` asks Google Play. |
| `PLAY_PACKAGE_NAME`, `PLAY_SERVICE_ACCOUNT_JSON` | unset | Needed for `STORE_MODE=play`. An unusable value falls back to `fake`, never to "accept everything". |
| `ADS_SSV_MODE` | verify | `insecure-dev` skips AdMob's signature check. Use it for local runs only. |

## The config document

`GET /carrom/v1/app-config` serves one document, and the server acts on the
same document: changing a number there changes the game without a release.
Every section is `#[serde(default)]`, so a document that leaves a field out
keeps that field's default. Each number is served as written and clamped where
it is used, as `turn_seconds` always was (`carrom/config.rs`).

| Field | Default | Clamped to | Meaning |
|---|---|---|---|
| `turn_seconds` | 20 | 5–120 | The turn clock. |
| `economy.welcome_coins` | 500 | 0–1,000,000 | Coins a new account starts with. |
| `room_cards.refill_when_below` | 1 | 0–1,000 | The refill clock runs only while a player holds fewer cards than this. |
| `room_cards.refill_to` | 10 | 0–1,000 | The free refill never lifts a wallet above this. |
| `room_cards.refill_step` | 10 | 0–1,000 | Cards per tick, never past `refill_to`. 0 switches the refill off. |
| `room_cards.refill_minutes` | 30 | 0–10,080 | From the clock starting to each tick. 0 credits at once. |
| `room_cards.price_coins` | 100 | 0–1,000,000 | Shop price of one card. `/catalog`'s `room_card_price_coins` serves it. |
| `room_cards.max_per_purchase` | 50 | 1–1,000 | Cards one `/shop/buy` may buy. |
| `room_cards.welcome` | 10 | 0–1,000 | Cards a new account starts with. |
| `matchmaking.bot_offer_after_seconds` | 30 | 5–600 | Alone in a queue this long, a player is sent `offer_bot_game`. |
| `match.disconnect_grace_seconds` | 60 | 10–600 | A dropped player's time to come back before forfeiting. |
| `match.timeouts_to_forfeit` | 3 | 1–10 | Turns in a row run out before a player forfeits. |
| `rooms.idle_minutes` | 120 | 10–1,440 | How long a room stays open after it was made or one of its games last started or ended. A room with a game in play never expires. |
| `tournaments.ready_seconds` | 60 | 15–300 | How long a tournament match's ready gate stays open. |
| `ads.rewarded_ad_units` | `[]` | | The owner's rewarded ad unit ids, `ca-app-pub-…/N` or just `N`. An SSV callback from another unit is not credited. Empty credits any unit and logs a warning on every callback. |

The other `economy` amounts and `flags` are as before, plus `tournaments`
(below), which a fresh document writes as `false`. What is not here on
purpose: the progression tables and the daily calendar are carrom-core's, the
multi-pot and per-report caps are a contract with the client's projection, and
the socket's idle timeout and flood limits are a contract with the client's
ping rate.

**Edited from the dashboard, not Remote Config** (owner's call, 4 October
2026). The document lives in the carrom database's `app_config` and is cached
for a minute. The hosted dashboard reads it at `GET /admin/config` and saves it
with `PUT /admin/config`, which refuses a save edited from an older
`config_version` (`409 stale_config`) and writes the changed sections to the
audit log. Firebase Remote Config belongs to the app, for settings only the app
uses; the server never reads it.

**The start countdown** (owner, 6 October 2026): the app plays a 3-2-1 before
a match's first turn, so the server adds `Timing::start_countdown_ms` (3 s) to
that turn's clock. The app's `MatchController.CountdownSeconds` is the same
length; change both together.

**The room-card refill** (owner's rule, 3 October 2026): a player who spends
their last card starts a clock, and 30 minutes later the wallet is topped up to
10 in one step. A player holding one card or more gets nothing. Cards that were
bought, rewarded or welcomed are never taken away, and a wallet at or above
`refill_to` never gets free cards. `refill_when_below = 4, refill_to = 4,
refill_step = 1` is the rule before it: a card every 30 minutes below 4. The
refill is lazy: any wallet read (`/me`, `/wallet`, the socket's
`wallet_update`, a room card being charged) credits what is due, under the
wallet's row lock, with the ledger key `refill:{user}:{clock start in µs}`.
`next_card_at` says when the next credit lands and is absent while no refill
runs.

## Endpoints

All of these are under `/carrom/v1`. The bearer token is the `access_token`
from `/auth/exchange`, whose `aud` is `carrom`. A chess token gets
`401 wrong_app`.

| Method and path | Notes |
|---|---|
| `GET /health` | Carrom's database only. The root `/health` stays chess's. |
| `GET /app-config`, `PUT /app-config` | Has an ETag, so an unchanged document costs a 304. PUT needs the `x-admin-token` header. |
| `POST /auth/exchange`, `/auth/refresh`, `/auth/link` | Same rules as chess: the age gate on first sign-in, and rotating refresh tokens with reuse detection. Providers `device`, `google`, `play_games` and `apple` (below). Unlike chess, an exchange that finds an account waiting to be deleted answers `410 account_deleted {erase_at, public_id, name}` unless it carries `restore: true` (absent means false for `device`, true for the rest). |
| `POST`, `GET`, `DELETE /auth/link-code`; `POST /auth/link-code/check`, `/auth/link-code/redeem` | Link codes (below). `403 feature_disabled` while `flags.link_codes` is off. |
| `GET /me`, `DELETE /me` | `/me` adds `identities` (providers, ascending) and `has_progress`. Delete has a 24 h grace period, cancels the live link code and revokes Apple's tokens; a sign-in with `restore` inside the grace brings the account back. |
| `GET /catalog`, `GET /wallet` | Wallet includes the last 20 ledger lines that moved coins or room cards. The room-card price is the config's `room_cards.price_coins`. |
| `POST /shop/buy`, `POST /shop/equip` | Buy needs an `idempotency_key`. Errors are `402 insufficient_funds` and `409 already_owned`. Equip also takes the cosmetics progression grants: carrom-core's `progression.json` items and the Journey's chapter boards. The shop sells nothing progression awards. |
| `GET /progress` | api.md's `Progress`. Makes the player's progress row on first read. |
| `POST /daily/claim` | The 7-day loop from `progression.json`, once per UTC day, otherwise `409 already_claimed`. Keeps the old `wallet`, `granted`, `next_claim_at` and adds `grants`, `progress`. A claim made under the old flat bonus counts as a day of the loop. |
| `POST /chest/free/open` | `409 nothing_banked`. A new player starts with one chest banked; a full bank stops the clock. |
| `POST /missions/claim` | `404 no_such_mission`, `409 not_complete`, `409 already_claimed`. |
| `POST /journey/verify` | Replays the strikes with carrom-core. `404 no_such_stage`, `422 bad_shot {index, reason}`, `422 not_won {reason}` where reason is `forbidden`, `out_of_shots` or `incomplete` (the strikes ran out first). Answers this replay's `stars`. |
| `POST /journey/checkpoint` | `404 not_a_checkpoint`, `409 not_cleared`, `409 already_claimed`. The last stage's checkpoint adds the chapter's board. |
| `POST /games/report` | Idempotent on `local_id` (`400 bad_local_id`); `400 bad_kind` for anything but `computer` and `pass_and_play`. Takes an optional `fouled`, without which a win is not a clean win. Pass and play is recorded and pays nothing. |
| `POST /career/result` | Idempotent on `local_id`. `404 no_such_event`, `409 locked {needs}` where `needs` is `"5 district titles"` or the id of the event to win first. An event already won answers 200 with no grants. |
| `POST /rooms`, `POST /rooms/join`, `DELETE /rooms/{id}` | Creating a room is free. Each match it starts costs the host one room card (below); a tournament room costs one card per tournament. `kind` is `friendly` (absent) or `tournament` (below). |
| `POST /rooms/{id}/voice` | A 10-minute LiveKit token `{url, token, room}` for a member of that open room: identity is the member's `public_id`, microphone only, no data channel. `404 no_such_room` for anyone not in it, `403 voice_not_permitted` for under-13 accounts, `403 feature_disabled` with the `voice` flag off, `503 voice_not_configured` without `CARROM_LIVEKIT_*`. |
| `POST /store/play/verify` | Grants once per `(store, order_id)`, then consumes. A replay returns the first grant, and another account's order gets `409 order_owned_by_other`. |
| `POST /ads/ticket` | Gives the `custom_data` for AdMob SSV. Answers `429 ad_cap_reached` at `ad_daily_cap`, which counts today's credits plus every ticket still redeemable. |
| `GET /ads/ssv` | AdMob's callback. Credited once per transaction and once per ticket. A bad signature gets 403, anything verified gets 200 (below). |
| `GET`, `POST` and `PUT /admin/*` | The admin API, behind `x-admin-token`, including `GET`/`PUT /admin/config`. CORS answers only `CARROM_ADMIN_ORIGINS` (GET, POST, PUT, OPTIONS; headers `x-admin-token`, `content-type`). The dashboard page is static, on Firebase Hosting (`admin/` in the carrom-guys repository). |
| `GET /admin` | `302` to the first admin origin, so old bookmarks of the embedded page still land on the dashboard. |
| `GET /ws?token=…&platform=…&build=…` | The realtime socket. See below. |

Every request may carry `platform`/`build`, as query parameters or as
`x-client-platform`/`x-client-build` headers. A build below
`min_supported_build` gets `426 update_required`, and the socket is closed with
4001.

## Play Games sign-in

The app sends a Play Games server auth code as `token` with `provider:
"play_games"`. The server trades it at Google's token endpoint for an access
token (the web client's id and secret, `redirect_uri` empty), asks
`games/v1/players/me` who it belongs to, and the identity is `play_games` /
`playerId` (`carrom/play_games.rs`). The shared `Verifiers` are synchronous
JWT checks, so carrom's handlers verify the code first and pass the identity
to `Accounts::exchange_verified` / `link_verified`, where every other rule
lives.

- A new account takes the Play Games display name when the app sends none,
  unless it is a child's (`under_13` keeps a generated name) or the name fails
  carrom's name rules.
- Google redeems a code once, and a first sign-in spends it before learning
  the account is new. A sign-in that stops at `400 age_bracket_required`
  remembers the player for 10 minutes, so the retry that answers the age gate
  may send the same code. Every other retry needs a fresh code.
- Errors are the ones each endpoint already uses for Google, read from
  Google's `error` field, not its status (Google answers 400 both for the
  player's code and for requests that are ours):

  | Answer | Endpoint | When | The app |
  |---|---|---|---|
  | `401 bad_identity` | exchange | Google said `invalid_grant`: the code was used, expired or made up | asks Play Games for a fresh code |
  | `401 bad_identity_token` | link | the same | the same |
  | `400 unknown_provider` | exchange | no `CARROM_PLAY_GAMES_CLIENT_ID` / `_SECRET` here | stays a guest |
  | `501 provider_not_configured` | link | the same | stays a guest |
  | `409 identity_taken` | link | the player belongs to another account | offers to switch |
  | `503 provider_unavailable` | both | Google refused this server (`invalid_client`, `unauthorized_client`, `invalid_request`, `redirect_uri_mismatch`, any 401/403, the Games API switched off), or could not be reached or failed (timeout, 5xx, 429, an answer we cannot read) | says try later |

  The `message` is a fixed sentence and never carries Google's answer.
  That goes to the log, one line per failure, with `step` (`token` or
  `player`), `class` (`code_refused`, `client_rejected` or
  `google_unavailable`), the status, and Google's `error` and
  `error_description` (or a Games API error's `reason`, such as
  `accessNotConfigured`); never the code. `client_rejected` is logged as an
  error: every player is failing until the configuration is fixed.

## Accounts on several phones

The contract is carrom-guys ADR 0008 and docs/api.md "Accounts". Two
accounts are never merged. A phone reaches an account through identities
(`device`, `play_games`, `apple`, and `google`, which is recorded and not yet
signed in with), and a link code carries an account to another phone.

- **Link codes** (`carrom/link_codes.rs`): six characters of the room-code
  alphabet, ten minutes, single use, one live per account, five made an
  hour. Stored as two HMACs keyed from `JWT_SECRET_CARROM`: of the first
  three characters (which finds the code) and of all six (which proves it).
  A wrong guess whose first three characters name a live code counts against
  it, and the fifth locks it. Each device fingerprint and signed-in account
  gets five wrong guesses in 15 minutes, each address twenty an hour (the
  last `X-Forwarded-For` entry, or the socket's peer: `main` serves with
  connect info), and the server 300 an hour, after which every check and
  redeem is refused for the rest of the hour and an error is logged. Those
  counts are in memory. A guess is counted when it is let through, before the
  database judges it, and handed back if it proves right, so guesses sent at
  once cannot all pass before the first is counted. A code is judged while
  its row is held (`for update`), so once the fifth wrong guess locks it no
  guess waiting behind that one finds it live.
- **A redeem** signs the phone in to the code's account in one transaction:
  the code is spent, the phone's fresh device id is attached when nobody
  holds it, its Play Games or Apple identity is attached, or moved off an
  account with no progress (the only move there is, `account::attach` with
  `may_move`), and the session is issued. A phone whose own account has
  progress must name it in `leave_behind` first. What could not be attached
  is listed in `not_attached` and never fails the redeem.
- **`has_progress`** (`account::has_progress`): XP; a Journey star, career
  win, badge, online match result or reported game; a ledger entry other than
  `welcome` and `refill`; an item not from the starter kit; or a friend.
- **The record:** every code made, cancelled, locked and redeemed, every
  account left behind and every identity linked or moved is a log line
  (account ids, never a code, token, nonce or whole fingerprint) and a row of
  `account_events`, which the admin `users/{id}` answer carries.

## Sign in with Apple

`carrom/apple.rs`. The identity token is verified against Apple's keys
(fetched at boot, hourly, and on a key id we do not hold, at most once a
minute), with issuer `https://appleid.apple.com`, an audience from
`CARROM_APPLE_AUDIENCES`, 30 s of leeway, and a `nonce` claim equal to the
lowercase hex SHA-256 of the body's `nonce`. A nonce is spent only by a
request that succeeds, and remembered in `apple_nonces` for the token's life,
so the age gate's retry and the switch after `identity_taken` can send the
same token. Apple is deliberately not in carrom's `Verifiers`, which would
take a token without its nonce.

With the team's key, the credential's `authorization_code` is traded at
Apple's token endpoint (client id: the token's audience; client secret: an
ES256 JWT from the key) and the refresh token kept in `apple_tokens`. `DELETE
/me` revokes it; the hourly sweep retries what failed, and revokes before it
erases. An account is still erased on time when Apple keeps refusing, which
is logged as an error.

## The Google identity from Play Games

When the app asks Play Games for a code with `OPEN_ID`, Google's token answer
carries an `id_token`. Its issuer, audience (the web client id) and expiry
are checked; it came from Google over TLS on a request this server made, so
its signature is not (OpenID Connect Core 3.1.3.7). Its `google` identity is
recorded on the account the request signed in to, linked or redeemed into,
when nobody holds it, and never moved. In a redeem only when the Play Games
player itself is now on that account: one left on another account keeps its
Google identity for its own next sign-in, so one person is never split across
two accounts. It never changes an answer.

## AdMob callbacks

`GET /ads/ssv` is verified as Google's reference verifier (Tink's
`RewardedAdsVerifier`, which the AdMob SSV docs point to) verifies it:
the query is percent-decoded (`%XX` only, `+` kept), the signed content is
everything before `&signature=`, and `signature` then `key_id` must end
it. The parameters acted on (`ad_unit`, `custom_data`, `transaction_id`)
are read from that signed content, never from the URL again, and a
callback naming one of them twice is refused: a value that decodes to
`x&ad_unit=…` would otherwise smuggle in a second ad unit. The tests run
Tink's own cases with its sample key pair.

Keys come from gstatic hourly, and again at once when a callback names a
key id we do not hold (at most one fetch a minute, so forged key ids
cannot make us hammer gstatic). A failed scheduled fetch is retried after
a minute, not an hour.

A verified callback is credited only from one of `ads.rewarded_ad_units`:
Google signs every publisher's callbacks with the same keys, so anyone's
rewarded unit could otherwise send a Carrom ticket. While the list is
empty every unit is credited and each callback logs a warning, so
nothing breaks before the owner fills it in.

A ticket has one horizon, `expires_at` (an hour): until then it counts
against `ad_daily_cap`, whatever day it was issued, and can be redeemed;
after it, neither. A ticket that dropped out of the cap could otherwise be
banked and redeemed past it.

Refusals answer `403 bad_signature`; anything verified answers `200
{credited, reason}`, where `reason` is `no_ticket`, `unknown_ad_unit`,
`duplicate`, `unknown_ticket` or `expired`. AdMob retries anything else,
and none of these improve on a retry.

## The socket

- The server is authoritative. A `shoot` names the turn number
  (`state.shot_number`) it was aimed at. The server runs `apply_shot` and
  broadcasts `shot_result` with the new state and its `state_hash`. A
  duplicate `shoot` for a turn already played gets the stored `shot_result`
  back and is not simulated again.
- `turn` carries `remaining_ms`. That is 20 s (`turn_seconds`) plus the
  previous shot's simulated duration, so animating a shot does not eat into the
  next player's clock. A turn that runs out is `turn_skipped`, and three
  consecutive timeouts (`match.timeouts_to_forfeit`) forfeit the player.
- A disconnect gets 60 s of grace (`match.disconnect_grace_seconds`),
  announced as `player_disconnected`, before
  the player forfeits. A reconnect inside the grace gets `state_resume` before
  anything else.
- In a 4-player game the others play on while two sides remain. A player who
  forfeits is announced as `player_disconnected` with `grace_seconds: 0`, and
  their turns are skipped with `turn_skipped`.
- **A room's start** (`room_start`) is checked for everything that could
  refuse it before the host's card is charged: an empty seat
  (`room_not_full`), a table carrom-core cannot deal (`bad_players`),
  someone still in another game or a start already under way
  (`already_playing`). The host gets the reason as an `error`. Only then is
  one card charged, under the ledger key `room:{room}:match:{match}`. The
  match id is minted by the hub and kept until a match starts with it, so a
  start refused after the charge (a guest left meanwhile) and retried pays
  once, and a restarted hub, which mints new ids, can never replay a key
  already paid. The key used to be `room:{room}:game:{n}`, counted in
  memory: after a restart the next game replayed `game:1` and started free.
- **A room in use stays open.** Each game that starts or ends in a room
  pushes its expiry to `rooms.idle_minutes` from then (`store::touch_room`),
  and the expiry sweep (every minute) skips rooms with a game in play or a
  start waiting on its room card (closed then, the charge would pay for a
  game never dealt). A room that closes tells the members still in its lobby `error{code:
  "room_closed"}` with the reason in `message`: it expired after so many
  minutes without a game, a moderator closed it, or everyone left. Before 21
  October 2026 rooms closed at creation plus `idle_minutes` even mid-game,
  and every member was told the host had closed it.
- Quick match queues are per mode and player count. A player alone in a queue
  for 30 s (`matchmaking.bot_offer_after_seconds`) is sent `offer_bot_game`
  once. The bot game itself is client-side.
- `aim` is relayed as `opponent_aim`, at most 10 a second, and only from the
  player on turn. `emote` is relayed as is.
- Each account has one socket. A second socket closes the first with 4005. A
  socket silent for 45 s is closed with 1001. A connection that floods (over
  20 messages a second sustained, burst 40) has the excess dropped, and after
  200 drops it is closed with 1008.
- A quick-match winner's `game_over` carries `rewards.coins`: `win_coins`,
  capped at `win_coins_daily_cap` a UTC day, and 0 for a void game (below).
  A `wallet_update` follows it.
- Each player's `game_over` also carries their `grants` (the `match` grant
  shows its XP and the win coins again, then level-ups, divisions, badges)
  and `rating {before, after, division}`. Quick match is ranked by chess's
  Glicko-2 (`rating.rs`) from 1000. Partners in Classic are not rated
  against each other, and two losers of a four-way Freestyle game are not
  rated against each other either.
- **Friendly rooms pay and count nothing** (owner, 21 October 2026): no win
  coins, XP, levels, counters, missions, badges, first-win bonus, streak or
  rating. Their `game_over` has `rewards: null`, no `rating` and no
  `grants`, and no `wallet_update` follows. The match is recorded and its
  `match_results` rows are written (empty), and the room's scoreboard counts
  it. What a match pays is its `MatchKind` (`quick`, `friendly`,
  `tournament`), set where it starts and never read off `room_id`; a
  tournament match settles like a friendly. Nothing granted by rooms
  before this was taken back.
- A player who leaves (resigns, is abandoned or times out) before their 3rd
  strike (`online_min_shots`) has quit. A quit earns and counts nothing and
  ends the streak, but in quick match it is still a rated loss, so leaving
  early dodges nothing. A player still at the table when the board is decided
  has not quit, however few strikes they took, though carrom-core's `game_xp`
  pays a loss under 3 strikes no XP.
- A game that ends by a forfeit in which every loser quit is void: nobody
  played the winners, so they get no win coins, XP, counters, missions,
  badges or rating from it. Without this, a second account that resigns at
  once paid its owner without limit.
- Reaching a division pays its reward and badge once, for every division at
  or below the new rating, so a first ranked win at 1000+ pays Silver.
- What each player took is kept in `match_results`, so a player who was away
  when the game ended gets the same rating and grants with the late
  `game_over`.

## Tournament rooms

The contract is carrom-guys docs/api.md, "Tournament rooms", and its ADR
0007. A room of kind `tournament` seats 3 to 8, and its host starts a
single-elimination knockout among everyone in it, on one room card.

- **The flag ships off, and must be written off.** `flags.tournaments`
  gates creating, joining and starting one (`403 feature_disabled`, or the
  socket error). A fresh document writes it `false`, but the live document
  was saved before the flag existed, and an absent flag counts as **on**:
  write `"tournaments": false` on the dashboard before this server deploys,
  and `true` when the owner opens them. The app reads an absent flag as off.
- **Features, not rules, say an app has the screens.** A socket names
  `features=tournaments`; REST sends `x-client-features: tournaments`
  (`hub::Features`). Joining a tournament room without it is `409
  room_needs_update`, checked before every other refusal once the code names
  an open tournament room. Only sockets with it get a tournament room's
  `room_update`, `tournament_update` and spectate messages; one without it
  hears `error{room_needs_update}` at connect and on `state_request`.
- **The hub runs it** (`carrom/hub/tournament.rs`) on carrom-core's
  `bracket`. The draw is seeded from the tournament id the hub mints at
  `room_start`. Every match of a round opens behind its own ready gate; the
  match is dealt as soon as both players say `tournament_ready`; a gate that
  closes with one player ready is a walkover, with none nobody goes
  through. Each match is an ordinary 1v1 room match of kind `Tournament`, on
  the room's rules version and mode, so it settles like a friendly. A shared
  win (a tied Freestyle board) sends the better seed through, and the
  match's `game_over` names only that one (`one_through`), for its players
  and watchers alike: the app words "You go through" from `game_over`.
- **Leaving withdraws.** `DELETE /rooms/{id}` always leaves a tournament
  room. Leaving, opening or joining another room, or being taken out for
  another rules version resigns a live match of theirs, decides an open gate
  as a walkover, and loses every later match as soon as its other side is
  known. An entrant still in cannot `queue_join`.
- **Spectating** is the hub's too: `spectate {match_id}` answers
  `spectate_snapshot` and then every event of that match as `spectated`,
  from the same `broadcast` its players get. A watch belongs to a socket.
- **The record** is `tournaments` (migration 0013): written at the start,
  after every decided match and at the end (`Effect::RecordTournament`),
  versioned so a late write never replaces a newer one, and never written
  again once ended. Trophies are counted from it: finished tournaments a
  player is the champion of (`/me`, `/friends`, `PlayerView`).
- **A restart ends a running tournament** (`tournaments::end_interrupted`,
  at boot, before the hub serves anyone): abandoned (`server_restart`) with
  its results, nobody crowned, and the card its host paid given back once
  (`room:{room}:tournament:{id}:refund`, reason `room_refund`). A card
  charged for one that never started is given back too. Reconnecting, a
  member finds the room and that tournament as the database has them.
  **Deploys wait until none is running**: `GET /admin/rooms` lists each
  room's `kind`, its tournament's `status` and `round`, and
  `tournaments_running`. Two servers on one database would end each other's.
- **A moderator closing the room** abandons its tournament (`closed`, no
  refund); the last member leaving abandons it (`everyone_left`).

## Sparring bots

`crates/server/examples/carrom_sparring.rs` signs in as a device guest and
plays legal shots, aimed at coins, until game over. With the server running:

```sh
cargo build -p server --example carrom_sparring
B=./target/debug/examples/carrom_sparring

# quick match: two bots, one Freestyle game
$B --queue --name Alpha & $B --queue --name Beta

# a private room: the host claims the daily bonus for a room card, creates a
# room and writes its code; the guest joins by code; the host starts
$B --host --mode classic --code-file /tmp/code &
sleep 2; $B --join "$(cat /tmp/code)"

# four players
for n in 1 2 3 4; do $B --queue --players 4 --mode classic --name Q$n & done; wait
```

Each bot prints `GAME OVER … winners […], reason Finished` and exits 0. On
2026-09-30 all three runs above finished on the rules against a local server.
The Freestyle game took 47 shots and the Classic room game 34, and every
winner was paid 50 coins. The carrom database then held two `matches` rows, a
`room_start` ledger entry of −1 room card and the `win` entries.

## Tests

```sh
cargo test -p server --lib carrom           # hub rules, config, catalog (unit, no database)
cargo test -p server --test carrom_db_test  # database creation, shared platform columns, ledger rules
cargo test -p server --test carrom_ws_test  # real sockets: queue → shot → resign → paid; room card; 4005; ranked
cargo test -p server --test carrom_progress_test  # every progression endpoint and error; single grants under retries and concurrency
```

To try a purchase and an ad reward locally (with `ADS_SSV_MODE=insecure-dev`):

```sh
T=<access_token>
curl -s -XPOST localhost:8080/carrom/v1/store/play/verify -H "Authorization: Bearer $T" \
  -H 'content-type: application/json' \
  -d '{"product_id":"coins_1000","purchase_token":"test-1","order_id":"GPA.local-1"}'
TICKET=$(curl -s -XPOST localhost:8080/carrom/v1/ads/ticket -H "Authorization: Bearer $T" \
  -H 'content-type: application/json' -d '{"reward":"coins"}' | jq -r .ticket)
curl -s "localhost:8080/carrom/v1/ads/ssv?custom_data=$TICKET&transaction_id=local-1&ad_unit=dev"
```

## Known gaps

- **`STORE_MODE=play` has never talked to Google.** It follows the Android
  Publisher API (`purchases.products.get`, then `:consume`) with the shared
  service-account flow, but it is untested without the app's service account
  and a real purchase. Play RTDN (refunds and voided purchases) is not handled.
- **AdMob verification is tested against Google's sample keys and keys made
  in the test, not a real callback.** The live key file parses (checked 21
  October 2026). Check the first real callback in the logs.
- **No idle-timeout test.** The 45 s idle close is implemented, but a test
  would take 45 s.
- **The hub is in memory.** A restart drops running matches and lobbies. Rooms
  survive in the database and re-sync when someone next joins; a tournament
  room is rebuilt when a member reconnects. A running tournament does not
  survive a restart: it is abandoned and its card refunded (above).
- **Rooms must be full to start.** A 4-seat room with 2 players cannot start a
  2-player game (carrom-core plays 2 or 4). A 3-player game does not exist.
- **The catalog is compiled in** (`carrom/catalog.rs`) and is not yet in the
  config document.
- **Build.** The workspace needs `../carrom-guys/core-rs` on disk. CI and the
  Dockerfile do not have it yet (ADR 0011).
- **Online cushion pots are not counted.** A match's `ShotOutcome` does not
  say whether the striker met a cushion first, and the rule that decides it
  is private to carrom-core's `challenge`. Offline reports count them.
- **Journey chapter boards past the first have no item entry.** `board.mumbai`
  and the rest are in neither the shop catalog nor `progression.json`'s
  items. `/shop/equip` takes them by reading journey.json, but nothing gives
  the client their display names.
- **With quick match "Coming soon" in the app, the online mission and
  badges cannot be earned.** Rooms were the only online play, and a friendly
  now counts for neither `win_online` nor `online_debut` and the rest.
- **A `game_over` delivered late can miss its grants** if the player
  reconnects in the moment between the match ending and its settlement
  committing. It then carries the result alone.
