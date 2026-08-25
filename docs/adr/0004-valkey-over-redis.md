# 0004 — Valkey rather than Redis

Status: accepted · 2026-08-25

## Context
Live game state, the matchmaking queue, and presence need an in-memory store.
Redis 8 is tri-licensed: RSALv2, SSPLv1, or AGPLv3.

## Decision
Valkey 8 (BSD-3-Clause), the Linux Foundation fork of Redis 7.2.4.

## Why
To be clear, Redis would **not** have contaminated us. We run it as a separate
process and speak to it over its wire protocol using the BSD-3-Clause `redis`
crate. A separate program spoken to over a protocol is not a derivative work,
so nothing propagates — see ADR 0005 for the mechanism.

But the choice is free right now and eliminates a question that would otherwise
need re-explaining to every new engineer, auditor and investor. Valkey is
wire-compatible and drop-in for the same client crates.

## Consequences
- Free at Phase 0. Migrating at Phase 8 would not have been.
- If a managed Redis is later preferred for operational reasons, that is fine —
  revisit knowing the licensing is a non-issue either way.
