# ADR 0009 — Configuration has two interchangeable sources

**Status:** accepted, 2026-08-27
**Supersedes part of:** the implicit "config lives in Postgres" assumption in
ADR 0002.

## Context

Every feature in the app can be switched off, and the difficulty ladder is
served rather than compiled in. Where those values *come from* is a separate
question from what they mean, and we wanted both answers available:

- **Postgres.** No external dependency, no per-read cost, and the configuration
  is in the same backup as everything else. Written by `PUT /v1/app-config`
  behind an admin token — which means a shell, a secret and a `curl`.
- **Firebase Remote Config.** A row of switches in a console. Somebody who
  wants to turn arenas off at nine on a Sunday evening should be able to,
  from a phone, without a deploy or a shell.

The second is what was actually asked for, and it is plainly the better
*operator* experience. It is also metered, and the naive integration is a
billed HTTP request on every flag check — and a flag is checked on nearly every
request this server handles.

## Decision

One `ConfigService` with a pluggable source, chosen at startup by
`CONFIG_SOURCE=db|firebase`, and **a cache in front of both**.

The cache is not an optimisation. Before it, every flag check was a database
round trip; against Remote Config the identical code would be a billed fetch
per check. The TTL (`CONFIG_TTL_SECONDS`, default 60) makes that one fetch a
minute for the entire server regardless of traffic.

Both sources map onto the same `AppConfig`. In Remote Config that is:

| Parameter | Type | Meaning |
|---|---|---|
| `flag_<feature>` | boolean | one switch per feature — 14 of them |
| `config_version` | number | bumped so clients can tell it changed |
| `min_supported_build` | JSON | `{"android": 1400, "ios": 1398}` |
| `latest_build` | JSON | same shape |
| `update` | JSON | the update prompt |
| `maintenance` | JSON | `{"active": false}` |
| `time_controls` | JSON | `["1+0", "3+2", ...]` |
| `difficulty` | JSON | the ladder |

One boolean parameter per feature rather than one JSON blob of flags, because
a row of switches is what somebody actually wants to operate. A blob means
editing JSON by hand in a web textarea to disable one thing.

### Rules that survive the source change

- **Absent means ON.** A feature the configuration has never heard of belongs
  to a *newer* build. Defaulting it off would break every release that shipped
  ahead of a console change.
- **Failing to read fails OPEN**, and serves the last good document. A
  configuration outage must not be able to switch the product off — a far worse
  failure than briefly serving something somebody meant to disable.
- **One bad parameter costs that parameter.** A mistyped JSON value falls back
  to the compiled-in default for that field alone, rather than failing the
  document. A typo in a console field should not be an outage.
- **A flag is refused by its own endpoint**, not merely hidden in the UI. An
  old build has never heard of the flag and a hostile one does not care.
- **A write invalidates the cache**, so `PUT /v1/app-config` takes effect
  immediately on the server that accepted it. A write that appears not to have
  worked for a minute is a write nobody trusts.

### The client

The same swap exists on the device (`CHESSMATE_CONFIG_SOURCE`), and **defaults
to the server** — deliberately. Whatever the server reads from reaches every
install through one server-side fetch a minute. Pointing the app at Remote
Config directly is a fetch per install per interval, which is the thing
Firebase bills for, to buy one property: the app keeps working to a fresh
configuration with our server unreachable.

Take that trade when you want it. Do not take it by accident.

## What would make us reverse this

- **If Remote Config's quota or latency became a problem in practice**, drop to
  Postgres as the source and keep the console as a write-through: the console
  edits Remote Config, a job copies it into `app_config`, and the server never
  reads Firebase on a request path at all.
- **If two sources ever disagree in a way that confuses an operator** — someone
  editing the console while `CONFIG_SOURCE=db` and wondering why nothing
  happened — collapse to one. The `/v1/app-config` response includes
  `config_version`, and the startup log says which source is live; if that
  turns out not to be enough, this ADR was wrong.

## What this does not cover

Firebase Remote Config's own client SDK — the `flag()` helper on
`FirebaseServices` for soft client-only choices — is a different thing and
still exists. It never carries kill switches. See `docs/firebase-setup.md`.
