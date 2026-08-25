# 0001 — Flutter for the client

Status: accepted · 2026-08-25

## Context
The product is a chess game for Android and iOS with online multiplayer, voice
chat, and an offline computer opponent. The obvious alternative was Unity.

## Decision
Flutter.

## Why
Strip the app down and roughly 70–80% of its screens are lists, forms and chat:
lobby, matchmaking, profile, rating history, settings, puzzles, achievements,
analysis. The board is one screen, 2D, with no physics and no simulation loop.
Unity is excellent at the 20% and slow at the 80%, and the 80% is where the
schedule goes.

Supporting factors: `dart:ffi` gives one native binding for both platforms
instead of two plugins; app size ~15–25 MB against Unity's ~60–90 MB; sub-second
hot reload; accessibility, text scaling and RTL inherited rather than built.

## Consequences
- No built-in particle or physics editor. Board effects are hand-built with
  Flame or shaders.
- No Unity-asset-store equivalent for piece sets; expect to commission or licence.
- **Reopen this decision if a 3D or AR board becomes a core differentiator.**
  That is the one requirement that would flip it.
