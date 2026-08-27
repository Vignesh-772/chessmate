import 'dart:math' as math;

import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/settings.dart';
import '../pieces/clay_piece.dart';

// The app's own colours, so an icon cannot drift from the product it opens.
const _ground = Color(0xFF10201A);
const _deep = Color(0xFF0A1712);
const _brass = Color(0xFFC9A227);
const _brassLow = Color(0xFF9C7A18);
const _buff = Color(0xFFE8EBE3);
const _felt = Color(0xFF3E6B54);

/// The candidate app icons.
///
/// Drawn rather than exported, so every one of them is the same shapes the
/// board uses. An icon that does not look like the app it opens is a small
/// broken promise, repeated on every home screen.
enum IconOption {
  knightOnBrass('Knight on brass', 'The piece everyone recognises, on the accent'),
  brassOnDeep('Brass knight', 'Inverted — accent mark on the app’s own ground'),
  cornerBoard('Board corner', 'Four squares and a knight standing on them'),
  crownedKing('Crowned king', 'The one piece nameable from across a room'),
  monogram('Monogram', 'A C and M cut by a board diagonal'),
  splitPawn('Split pawn', 'A pawn straddling the light/dark divide');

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
    required this.option,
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
    return ClipRRect(
      // Android and iOS both mask this themselves; the radius is for the
      // preview sheet, so a choice is judged the way it will be seen.
      borderRadius: BorderRadius.circular(rounded ? size * 0.22 : 0),
      child: SizedBox.square(
        dimension: size,
        child: switch (option) {
          IconOption.knightOnBrass => _piece(
              background: const LinearGradient(
                begin: Alignment.topLeft,
                end: Alignment.bottomRight,
                colors: [_brass, _brassLow],
              ),
              role: Role.knight,
              side: Side.black,
            ),
          IconOption.brassOnDeep => _piece(
              background: const LinearGradient(
                begin: Alignment.topLeft,
                end: Alignment.bottomRight,
                colors: [_ground, _deep],
              ),
              role: Role.knight,
              side: Side.white,
              tint: _brass,
            ),
          IconOption.cornerBoard => _cornerBoard(),
          IconOption.crownedKing => _piece(
              background: const LinearGradient(
                begin: Alignment.topLeft,
                end: Alignment.bottomRight,
                colors: [_ground, _deep],
              ),
              role: Role.king,
              side: Side.white,
              tint: _brass,
            ),
          IconOption.monogram => _monogram(),
          IconOption.splitPawn => _splitPawn(),
        },
      ),
    );
  }

  Widget _piece({
    required Gradient background,
    required Role role,
    required Side side,
    Color? tint,
  }) =>
      DecoratedBox(
        decoration: BoxDecoration(gradient: background),
        child: Center(
          child: SizedBox.square(
            // Generous margin: launcher icons are masked to a circle on some
            // Android skins, and anything near the edge loses its head.
            dimension: size * 0.68,
            child: tint == null
                ? ClayPiece(role: role, side: side, shadow: false)
                : ColorFiltered(
                    colorFilter: ColorFilter.mode(tint, BlendMode.srcATop),
                    child: ClayPiece(role: role, side: side, shadow: false),
                  ),
          ),
        ),
      );

  Widget _cornerBoard() => Stack(
        fit: StackFit.expand,
        children: [
          const ColoredBox(color: _buff),
          // A 2x2 corner rather than a whole board: eight ranks at 48 pixels
          // is a grey square, and four squares still says "chess".
          Align(
            alignment: Alignment.topRight,
            child: FractionallySizedBox(
              widthFactor: 0.5,
              heightFactor: 0.5,
              child: const ColoredBox(color: _felt),
            ),
          ),
          Align(
            alignment: Alignment.bottomLeft,
            child: FractionallySizedBox(
              widthFactor: 0.5,
              heightFactor: 0.5,
              child: const ColoredBox(color: _felt),
            ),
          ),
          Center(
            child: SizedBox.square(
              dimension: size * 0.62,
              child: ClayPiece(
                role: Role.knight,
                side: Side.black,
                shadow: false,
                style: PieceStyle.clay,
              ),
            ),
          ),
        ],
      );

  Widget _monogram() => DecoratedBox(
        decoration: const BoxDecoration(
          gradient: LinearGradient(
            begin: Alignment.topLeft,
            end: Alignment.bottomRight,
            colors: [_ground, _deep],
          ),
        ),
        child: CustomPaint(painter: _MonogramPainter()),
      );

  Widget _splitPawn() => Stack(
        fit: StackFit.expand,
        children: [
          CustomPaint(painter: _DiagonalPainter()),
          Center(
            child: SizedBox.square(
              dimension: size * 0.66,
              child: const ClayPiece(
                role: Role.pawn,
                side: Side.black,
                shadow: false,
                style: PieceStyle.flat,
              ),
            ),
          ),
        ],
      );
}

/// The chosen mark, on its own and on nothing.
///
/// Android's adaptive icons composite a foreground over a background and then
/// mask the pair to whatever shape the launcher likes — a circle, a squircle,
/// a teardrop. Only the middle two thirds is guaranteed to survive that, so
/// the mark is drawn well inside its box rather than filling it.
class AppIconForeground extends StatelessWidget {
  const AppIconForeground({super.key, this.size = 1024});

  final double size;

  @override
  Widget build(BuildContext context) => SizedBox.square(
        dimension: size,
        child: Center(
          child: SizedBox.square(
            // The painter's own content fills about seven tenths of the box
            // it is given, so this scale lands the mark at roughly 62% of the
            // icon -- inside Android's 66% guaranteed-visible zone with a
            // little to spare, and not so small that the launcher shows mostly
            // background.
            dimension: size * 0.86,
            child: CustomPaint(painter: _MonogramPainter()),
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

/// A C and an M.
class _MonogramPainter extends CustomPainter {
  @override
  void paint(Canvas canvas, Size size) {
    final s = size.width / 100;
    final stroke = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = 11 * s
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round
      ..color = _brass;

    // The C: an open arc, so it reads as a letter rather than a ring.
    canvas.drawArc(
      Rect.fromCircle(center: Offset(42 * s, 44 * s), radius: 22 * s),
      math.pi * 0.35,
      math.pi * 1.3,
      false,
      stroke,
    );

    // The M, overlapping the C's opening the way a ligature would.
    final m = Path()
      ..moveTo(52 * s, 74 * s)
      ..lineTo(52 * s, 44 * s)
      ..lineTo(66 * s, 60 * s)
      ..lineTo(80 * s, 44 * s)
      ..lineTo(80 * s, 74 * s);
    canvas.drawPath(m, stroke..color = _buff);
  }

  @override
  bool shouldRepaint(_MonogramPainter old) => false;
}

/// The light/dark divide a chess board is built on.
class _DiagonalPainter extends CustomPainter {
  @override
  void paint(Canvas canvas, Size size) {
    canvas.drawRect(Offset.zero & size, Paint()..color = _buff);
    final dark = Path()
      ..moveTo(size.width, 0)
      ..lineTo(size.width, size.height)
      ..lineTo(0, size.height)
      ..close();
    canvas.drawPath(dark, Paint()..color = _ground);
  }

  @override
  bool shouldRepaint(_DiagonalPainter old) => false;
}
