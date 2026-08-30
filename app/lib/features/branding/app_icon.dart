import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../pieces/clay_piece.dart';

// The app's own colours, so an icon cannot drift from the product it opens.
const _ground = Color(0xFF10201A);
const _deep = Color(0xFF0A1712);
const _brass = Color(0xFFC9A227);
const _brassLow = Color(0xFF9C7A18);

/// The ChessMate mark: the king, flat, in one colour.
///
/// **Why the king.** The product is named for what happens to it. ChessMate is
/// checkmate, and checkmate happens to exactly one piece on the board — no
/// other piece has any claim on the name. The cross on top is also the single
/// most nameable silhouette in the set: it is the piece you can identify from
/// across a room.
///
/// **Why this king.** The path is [kingPiece] — the same one the board draws —
/// rather than a king drawn for the icon. Drawing the mark from the board is
/// this file's whole premise; two drawings of the same piece drift the moment
/// either is touched.
///
/// **Why flat and why one colour.** Android 13 themed icons tint the adaptive
/// foreground to a single colour, so any mark whose parts are told apart by
/// colour rather than by shape collapses there. The moulded shading the board
/// uses would also turn to mud at 48 pixels. A silhouette survives both.
///
/// **What this costs.** A king is a tall, symmetrical column: 56 wide by 92
/// high, so fitted into a square icon it can occupy only 61% of the width
/// where the knight's near-square head occupies 92%. It therefore reads
/// smaller in the same tile, and its silhouette converges with the bishop's
/// as it shrinks. That trade was made deliberately — see ADR 0010.
class KingMark extends StatelessWidget {
  const KingMark({super.key, this.colour = _brass});

  final Color colour;

  @override
  Widget build(BuildContext context) =>
      CustomPaint(painter: _KingPainter(colour));
}

/// The candidate app icons.
///
/// Two, not six: they differ only in polarity, which is the one question the
/// drawing itself cannot answer. Everything else tried — a CM monogram, the
/// knight, two knights facing across a board, a piece standing on a board
/// square — lost for reasons recorded in ADR 0010 rather than kept here as
/// options nobody would pick.
enum IconOption {
  king('King', 'Brass mark on the app’s own ground'),
  kingInverted('King inverted', 'The ground and the accent swapped');

  const IconOption(this.label, this.blurb);
  final String label;
  final String blurb;
}

/// One candidate, drawn to fill its box.
///
/// Sized in a 1024 space and scaled, so the same widget is the source for a
/// 48-pixel launcher icon and a 1024 store listing.
class AppIcon extends StatelessWidget {
  const AppIcon({
    super.key,
    this.option = IconOption.king,
    this.size = 192,
    this.rounded = true,
  });

  final IconOption option;
  final double size;

  /// Rounded for previews. The exported source is square: iOS and the Play
  /// listing round it themselves, and a pre-rounded image shows its own
  /// corners inside their mask.
  final bool rounded;

  @override
  Widget build(BuildContext context) {
    final (ground, mark) = switch (option) {
      IconOption.king => (const [_ground, _deep], _brass),
      IconOption.kingInverted => (const [_brass, _brassLow], _ground),
    };

    return ClipRRect(
      // Android and iOS both mask this themselves; the radius is for the
      // preview sheet, so a choice is judged the way it will be seen.
      borderRadius: BorderRadius.circular(rounded ? size * 0.22 : 0),
      child: SizedBox.square(
        dimension: size,
        child: DecoratedBox(
          decoration: BoxDecoration(
            gradient: LinearGradient(
              begin: Alignment.topLeft,
              end: Alignment.bottomRight,
              colors: ground,
            ),
          ),
          child: Center(
            child: SizedBox.square(
              // Taller than the knight's 0.66 was: this mark is height-bound,
              // so the extra scale spends the width it is never going to use
              // rather than pushing the silhouette towards the corners.
              dimension: size * 0.72,
              child: KingMark(colour: mark),
            ),
          ),
        ),
      ),
    );
  }
}

/// The chosen mark, on its own and on nothing.
///
/// Android's adaptive icons composite a foreground over a background and then
/// mask the pair to whatever shape the launcher likes — a circle, a squircle,
/// a teardrop. Only the middle two thirds is guaranteed to survive that, so
/// the mark is drawn well inside its box rather than filling it.
///
/// This is also the Android 13 monochrome source, which the launcher tints
/// flat. See [KingMark] for why that constrains the mark to a silhouette.
class AppIconForeground extends StatelessWidget {
  const AppIconForeground({super.key, this.size = 1024});

  final double size;

  @override
  Widget build(BuildContext context) => SizedBox.square(
        dimension: size,
        child: Center(
          child: SizedBox.square(
            // Just inside Android's 66% guaranteed-visible zone.
            dimension: size * 0.64,
            child: const KingMark(),
          ),
        ),
      );
}

/// The background half of the adaptive pair: the app's own ground.
class AppIconBackground extends StatelessWidget {
  const AppIconBackground({super.key, this.size = 1024});

  final double size;

  @override
  Widget build(BuildContext context) => SizedBox.square(
        dimension: size,
        child: const DecoratedBox(
          decoration: BoxDecoration(
            gradient: LinearGradient(
              begin: Alignment.topLeft,
              end: Alignment.bottomRight,
              colors: [_ground, _deep],
            ),
          ),
        ),
      );
}

class _KingPainter extends CustomPainter {
  const _KingPainter(this.colour);

  final Color colour;

  @override
  void paint(Canvas canvas, Size size) {
    final path = kingPiece();
    // Fitted to the measured bounds rather than to constants. The piece path
    // is authored for a board square, where it shares a coordinate space with
    // five other pieces and stands on the bottom edge; alone in a square it
    // would sit low. Measuring means the mark re-centres itself if that path
    // is ever redrawn, instead of quietly drifting off centre.
    final bounds = path.getBounds();
    final scale =
        math.min(size.width / bounds.width, size.height / bounds.height);
    canvas.translate(
      (size.width - bounds.width * scale) / 2 - bounds.left * scale,
      (size.height - bounds.height * scale) / 2 - bounds.top * scale,
    );
    canvas.scale(scale);
    canvas.drawPath(path, Paint()..color = colour);
  }

  @override
  bool shouldRepaint(_KingPainter old) => old.colour != colour;
}
