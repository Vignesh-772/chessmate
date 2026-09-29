# 0011 — One server, several apps: a path per app, a token per app, a database per app

Status: accepted · 2026-09-30

## Context
Carrom Guys needs the same backend ChessMate already has: device and Google
sign-in, rotating refresh tokens, a served configuration document with kill
switches, account deletion with a grace period, a WebSocket gateway, and an
authoritative game loop. Running a second deployment would duplicate the
auth, deletion and configuration code, the TLS and DNS setup, and the on-call
surface, for an app whose traffic is a rounding error on the first.

So the ChessMate server becomes the "vickyapp platform": one process, one
deploy, one hostname (`api.vickyapp.in`), serving each app separately. The
questions are how a request says which app it is for, how a session is kept
inside its app, and where each app's data lives.

## Decision

### A path prefix per app, not a header
- ChessMate: `/chess/v1/*`, and also the legacy `/v1/*`.
- Carrom Guys: `/carrom/v1/*`.
- `/health` stays at the root, because the load balancer already probes it.

The app is chosen by the path because several callers cannot send custom headers:

- **AdMob server-side verification** calls a fixed URL we register in the AdMob
  console, with a query string it composes itself. There is no header to set.
- **Play real-time developer notifications** arrive by Pub/Sub push to a
  registered URL. Again no headers, and the body is Google's, not ours.
- **The web account-deletion form** is a plain HTML form post from the site. A
  form cannot add headers, and a CORS preflight for a custom header is a second
  thing to get wrong on the one page Play requires to work.

A header-routed design would therefore still need path routing for these, and
then there would be two routing schemes. A path is also visible in every
access log, proxy and trace without any configuration, which a header is not.

`/v1/*` is served forever, or at least until no supported ChessMate build uses
it. It is compiled into every build already in the stores, and those cannot be
recalled. `/v1` and `/chess/v1` are the same route table nested twice
(`api::router`), so they cannot drift apart. The client moves to `/chess/v1`
in a normal release, and `/v1` goes when `min_supported_build` passes the last
build that used it.

### The token names its app: `aud`
Session JWTs carry `aud: "chess"` or `aud: "carrom"`. Every app route verifies
the audience and answers a token for another app with **401 `wrong_app`**. A
distinct code matters: `invalid_token` sends a client round a refresh-and-sign-in
loop that can never succeed, while `wrong_app` says that the client is pointed
at the wrong app.

Each app also signs with **its own secret** (`JWT_SECRET`, `JWT_SECRET_CARROM`).
The audience stops a token being accepted by the wrong app. The separate secret
means that leaking one app's key lets nobody mint sessions for the other.
Because a foreign token then fails on its signature before its audience is
read, the verifier peeks at the unverified payload only to choose which
rejection to send. Nothing in it is believed.

A chess token **without** `aud` (minted before this change, alive for at most
fifteen minutes after the deploy) is read as chess. Carrom has never issued one,
so carrom refuses it.

Google sign-in is configured per app too (`GOOGLE_CLIENT_IDS`,
`CARROM_GOOGLE_CLIENT_IDS`). Each app has its own OAuth clients, and an id
token minted for one app's client id must not create an account in the other.

### A database per app
Carrom gets its own Postgres database (`DATABASE_URL_CARROM`) with its own
migrations (`crates/server/migrations_carrom/`). The two apps have separate
account namespaces:

- A player's ChessMate account and their Carrom Guys account are two accounts.
- Deleting one does not touch the other. That is what each store listing
  promises, and it is what the deletion form asks.
- One app's migration can never lock or rewrite the other's tables.

The auth, session, refresh-rotation, deletion and moderation code is **not**
copied. The carrom database carries the same platform tables (`users`,
`identities`, `refresh_tokens`, `app_config`, `deletion_requests`,
`push_tokens`, `blocks`, `reports`) with the same columns, and `store::*` is
called with the carrom pool. `carrom_db_test` compares the columns of those
tables in both databases, so a chess migration that changes one of them fails
until the carrom copy follows it.

Both databases can live on one Postgres instance, and today they do. The
separation is logical, not physical, which costs nothing now and makes moving
one app to its own instance a connection-string change.

The server creates the carrom database if it is missing, so local development
needs no extra step. A role without `CREATEDB` just logs the failure, and the
database has to be made by hand.

### Health
`/health` reports what it always reported: chess's Postgres and Valkey. Carrom's
database is reported at `/carrom/v1/health`. A carrom outage must not take
chess out of the load balancer.

## Consequences
- Chess and carrom share a process. A panic or an exhausted runtime in one
  takes the other down. At this traffic that is a fair trade for one deploy.
  It is also the first thing to revisit (below).
- **ChessMate's REST, socket and tests are unchanged.** `api::router` still
  serves `/health` and `/v1`, and existing tokens keep working.
- The server links `carrom-core` by path from the sibling repository. CI and
  the Dockerfile need that repository checked out beside this one, or the
  crate vendored or served from a git source, before either builds this branch.
- Two sweepers now erase expired account deletions, one per database.

## What would reverse this
- **One app's load or failures start to hurt the other.** Split the process:
  the path prefixes and the per-app databases already mark the seam, so this
  becomes two deployments behind one load balancer, routed on the same prefixes.
- **Accounts should span apps** (one vickyapp login, shared coins). The
  database-per-app split is then wrong for the platform tables. They would move
  to a shared accounts database, keyed by a platform user id, with a per-app
  profile table in each app database. Do not start sharing tables across the
  current databases piecemeal.
- **A caller appears that can only route by host.** Map
  `carrom.vickyapp.in` onto `/carrom/v1` at the proxy. That adds a routing
  input, and the prefixes stay as they are.
