# Vendored Stockfish

Version: **Stockfish 11** (tag `sf_11`, commit `c3483fa9a7d7c0ffa9fcc32b467ca844cfb63790`)
Upstream: https://github.com/official-stockfish/Stockfish
Licence: GPL-3.0-or-later (see COPYING.txt)

## Why 11 and not the current release

Stockfish 12 and later evaluate positions with an NNUE network that ships as a
separate file. The current one is **104 MB**. Embedding it would wreck the
15-25 MB app size that partly justified choosing Flutter (ADR 0001), and making
players download 104 MB on first run is a poor trade for strength *above* our
own ceiling: the hardest rung of the ladder targets 2900 (ADR 0006).

Stockfish 11 is the last release with classical evaluation and no network file.
It is 500 KB of source, needs nothing at runtime, and plays around 3300 on
desktop hardware — comfortably past what level 8 asks for.

If ChessMate ever wants engine-grade analysis rather than an opponent, add a
modern Stockfish as an optional download alongside this one. The
`EngineAdapter` seam (ADR 0006) is what makes that additive.

## Local changes

`main.cpp` is **not** vendored. Its four lines of initialisation live in
`../sf_bridge.cpp`, which runs the same UCI loop against in-memory streams
instead of the process's stdin and stdout. Everything else is upstream and
unmodified — keep it that way so a version bump stays a re-copy.
