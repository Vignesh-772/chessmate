# 0006 — An engine seam, with our own engine behind it first

Status: accepted · 2026-08-26

## Context
The offline opponent needs eight distinct strengths from roughly 600 to 2900.
Stockfish is the obvious engine, and ADR 0005 removed the licensing objection to
using it. Two practical facts got in the way of reaching for it immediately:

- The `stockfish` package on pub.dev (1.8.1) declares `sdk: '>=2.17.0 <3.0.0'`.
  It is Dart 2 only and will not resolve against our Dart 3.13 toolchain.
- Stockfish is a UCI *executable* that reads stdin. Embedding it means building
  it for the NDK and for CocoaPods, writing a C shim that redirects its streams
  through pipes, shipping an NNUE network, and binding all of it through
  `dart:ffi`. That is a substantial integration with a lot of device iteration.

Meanwhile the difficulty ladder — where the actual product value is — needs
nothing from Stockfish except a ranked list of moves.

## Decision
Define `EngineAdapter` first and put our own search behind it.

`DartEngine` is negamax with alpha-beta, quiescence, MVV-LVA ordering,
iterative deepening and tapered piece-square evaluation. `IsolateEngine` runs it
off the UI thread. Stockfish will arrive as a third implementation of the same
interface.

The interface is shaped so a UCI process satisfies it naturally: `multiPv` is
UCI's MultiPV, and `SearchLimits` maps onto `go depth` and `go movetime`.

## Why strength needs three levers
One engine with less thinking time produces a *bad* opponent, not a weak one: it
still plays flawless tactics and then hangs a queen at random, which reads as
broken. The ladder therefore combines:

1. **Search limits** — the ceiling on how well it can play.
2. **Blunder rate** — how often it declines to play its best move.
3. **A damage cap** — how bad that deliberate mistake is allowed to be. This is
   what separates "played the second-best move" from "hung the queen", and it is
   why the low levels feel weak rather than random.

A forced mate is never thrown away at any level. Mate scores sit far outside any
sane damage cap, so the filter excludes every alternative. That is deliberate: a
bot that will not finish a won game is more annoying than one that plays too well.

## Consequences
- **Levels 7 and 8 do not currently reach their stated targets.** `DartEngine`
  tops out around 1900-2000. They are listed at their intended strength so the
  ladder does not need renumbering when Stockfish lands, and the gap is real
  until it does. Levels 1-6 are served properly today.
- Stockfish integration is the remaining Phase 2 work: NDK and CocoaPods builds,
  a stream-redirecting C shim, an NNUE network in the bundle, and `dart:ffi`
  bindings on a background isolate. Nothing above it changes when it arrives.
- `DartEngine` doubles as the permissive-licence fallback ADR 0005 keeps open.
  If the client is ever kept closed, the ladder still works without Stockfish.
- The engine is injectable into `PlayComputerPage`, which is what lets tests run
  in-process instead of waiting on isolate startup.
- `IsolateEngine.stop()` is best-effort: the worker cannot be interrupted
  mid-search, so a stop marks the result stale rather than killing it. Worth
  replacing with a long-lived isolate and a control port if a level's move time
  ever grows past a few seconds.

## Testing note
Difficulty is tested against fixed rankings with a seeded generator rather than
by playing thousands of games: blunder rate, damage cap and mate preservation
are all properties of `MoveChooser`, and checking them directly is both faster
and more precise than inferring them from results.
