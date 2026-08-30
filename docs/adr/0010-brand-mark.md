# 0010 — The king, drawn from the board

Status: accepted · 2026-08-29
Replaces the CM monogram, chosen in 7b1e4af.

## Context
The app shipped a monogram: a brass **C** and a buff **M**, drawn as two
overlapping stroke paths. It was chosen from a sheet of six candidates and it
photographs well at 200 pixels. Two things are wrong with it, and only one of
them is a matter of taste.

**It does not say chess.** A C and an M on a dark square is a file converter, a
CMS, a unit-conversion tool. An icon on a home screen has one job — to be
found, by someone who is not looking hard, among forty others — and a monogram
does that only for a brand the viewer already knows. We are not that brand.

**It collapses under a themed icon.** Android 13 tints the adaptive foreground
to a single colour. The C and the M are told apart by *colour*, not by shape,
and the M's left stem sits inside the C's opening — so the moment both become
one colour the two letters fuse into an unreadable blob. This is not a
judgement call. The old candidate sheet rendered every option large and small
and never rendered one flat, so the failure could not be seen.

## Decision
The mark is **the king, flat, in brass on the app's own ground**, and its path
is `kingPiece()` — *the same one the board draws* — rather than a king drawn
for the icon.

**Why the king.** The product is named for what happens to it. ChessMate is
checkmate, and checkmate happens to exactly one piece on the board; no other
piece has any claim on the name. The cross on top is also the most nameable
silhouette in the set — the piece identifiable from across a room — and it is
what keeps the mark from reading as a generic figure.

**Why the whole piece, base included.** A knight is read from its head alone
and a plinth only adds a shape to lose. A king is read from the whole Staunton
column: cropped to the crown and collar it reads closer to a bishop, or to a
trophy. Both were rendered at 48 and 26 pixels before choosing.

**Why the board's king.** Drawing the mark from the board is this file's whole
premise. Two drawings of the same piece drift the moment either is touched, and
an icon that does not look like the app it opens is a small broken promise
repeated on every home screen.

**Why flat and one colour.** It has to survive the tint that broke the
monogram, and moulded shading turns to mud at 48 pixels regardless.

**Why brass on the deep ground, not inverted.** Both polarities work — that is
the one question the drawing cannot answer, so both stay in `IconOption`. The
dark ground wins because it is the app's own: the icon should predict the
screen it opens. A fully brass tile also competes with every other bright icon
on a home screen. Brass on the ground measures **7.4:1**, so the mark is not
carried by hue.

## What this costs, and why we accepted it
A knight was drawn, tested and adopted first; the king replaced it on the
strength of the name. The knight was the better *shape*, and the trade is
recorded here rather than argued away:

- **The king fills less of the icon.** Its bounds are 56 × 92 against the
  knight head's 70 × 76. Fitted by height into a square, a king can occupy
  **61%** of the width where the knight occupies **92%** — so it reads smaller
  in the same tile. `AppIcon` spends part of that back by scaling the mark to
  0.72 of the icon rather than the 0.66 the knight used; the width it gains is
  width the silhouette was never going to use.
- **Its silhouette converges as it shrinks.** At 26 pixels a king is legible as
  *a chess piece*; a knight is still legible as *a knight*. The king is
  distinguishable from the bishop and the pawn by the cross, which is the first
  detail to close up.
- **The cross carries a reading outside chess** that a horse's head does not.

These are real and were measured, not estimated. They lost to the name, which
is a product decision rather than a drawing one.

## What was rejected, and why
- **The knight.** Better geometry, no claim on the name. Kept in the board's
  piece set, where it belongs.
- **Two knights facing across a board**, for the other meaning of "mate".
  Correctly mirrored and rendered, it is two blobs at 48 pixels and noise at 26.
- **A piece standing on a board square.** The square reads as a caption plate
  under the mark, not as a board.
- **The moulded piece renderings.** Their highlights are the thing that dies at
  48 pixels.

## Consequences
- `kingPiece()` is public in `clay_piece.dart`. The piece and the mark cannot
  drift, because there is one path. Editing the board's king restyles the app
  icon — intended, and the golden sheet will show it.
- The mark is fitted to that path's **measured bounds**, not to constants. The
  piece is authored standing on the bottom edge of a board square; alone in an
  icon it would sit low.
- The candidate sheet gained a **monochrome row**. It is the check the old mark
  would have failed, and the only reason the failure was invisible is that
  nobody had rendered one.
- `app_icon_geometry_test.dart` asserts the mark stays inside the middle 66% of
  the adaptive foreground *and* fills at least half of it. Untagged, so it runs
  in CI — the golden sheet does not.
- Six `IconOption`s became two. What the others were is this document.

## What would reverse this
- **Thumbnail performance in the store.** The measured costs above are the ones
  to watch. If listing data shows the icon losing at 48 pixels, the knight is
  drawn, tested and one commit away.
- **A licensed piece set becomes the app's face.** The mark is the board's king;
  if the board's default stops being the drawn set, the icon should follow it
  rather than keep a shape the app no longer shows.
- **The name stops being ChessMate.** The king is here because of the name. Take
  the name away and the argument for it goes with it.
