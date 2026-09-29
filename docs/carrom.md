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
| `ADMIN_TOKEN` | unset, which makes config read-only | Shared with chess. Enables `PUT /carrom/v1/app-config`. |

## Endpoints

All of these are under `/carrom/v1`. The bearer token is the `access_token`
from `/auth/exchange`, whose `aud` is `carrom`. A chess token gets
`401 wrong_app`.

| Method and path | Notes |
|---|---|
| `GET /health` | Carrom's database only. The root `/health` stays chess's. |
| `GET /app-config`, `PUT /app-config` | Has an ETag, so an unchanged document costs a 304. PUT needs the `x-admin-token` header. |
| `POST /auth/exchange`, `/auth/refresh`, `/auth/link` | Same rules as chess: the age gate on first sign-in, and rotating refresh tokens with reuse detection. |
| `GET /me`, `DELETE /me` | Delete has a 24 h grace period, and signing in again cancels it. |
| `GET /catalog`, `GET /wallet` | Wallet includes the last 20 ledger lines. |
| `POST /shop/buy`, `POST /shop/equip` | Buy needs an `idempotency_key`. Errors are `402 insufficient_funds` and `409 already_owned`. |
| `POST /daily/claim` | Once per UTC day, otherwise `409 already_claimed`. |
| `POST /rooms`, `POST /rooms/join`, `DELETE /rooms/{id}` | Creating a room needs 1 room card. The card is charged at the first `room_start`. |
| `GET /ws?token=…&platform=…&build=…` | The realtime socket. See below. |

Every request may carry `platform`/`build`, as query parameters or as
`x-client-platform`/`x-client-build` headers. A build below
`min_supported_build` gets `426 update_required`, and the socket is closed with
4001.

## The socket

- The server is authoritative. A `shoot` names the turn number
  (`state.shot_number`) it was aimed at. The server runs `apply_shot` and
  broadcasts `shot_result` with the new state and its `state_hash`. A
  duplicate `shoot` for a turn already played gets the stored `shot_result`
  back and is not simulated again.
- `turn` carries `remaining_ms`. That is 20 s (`turn_seconds`) plus the
  previous shot's simulated duration, so animating a shot does not eat into the
  next player's clock. A turn that runs out is `turn_skipped`, and three
  consecutive timeouts forfeit the player.
- A disconnect gets 60 s of grace, announced as `player_disconnected`, before
  the player forfeits. A reconnect inside the grace gets `state_resume` before
  anything else.
- In a 4-player game the others play on while two sides remain. A player who
  forfeits is announced as `player_disconnected` with `grace_seconds: 0`, and
  their turns are skipped with `turn_skipped`.
- Quick match queues are per mode and player count. A player alone in a queue
  for 30 s is sent `offer_bot_game` once. The bot game itself is client-side.
- `aim` is relayed as `opponent_aim`, at most 10 a second, and only from the
  player on turn. `emote` is relayed as is.
- Each account has one socket. A second socket closes the first with 4005. A
  socket silent for 45 s is closed with 1001. A connection that floods (over
  20 messages a second sustained, burst 40) has the excess dropped, and after
  200 drops it is closed with 1008.
- A winner's `game_over` carries `rewards.coins`: `win_coins`, capped at
  `win_coins_daily_cap` a UTC day. A `wallet_update` follows it.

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
cargo test -p server --test carrom_ws_test  # real sockets: queue → shot → resign → paid; room card; 4005
```
