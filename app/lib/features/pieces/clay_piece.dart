import 'dart:math' as math;

import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

/// How a path is shaded, as distinct from which set it came from.
enum PieceRendering { moulded, flat }

/// Chess pieces drawn as shaded vector art rather than font glyphs.
///
/// The board used Unicode chess characters, which the system font renders as
/// dense pictograms: measured on a Pixel, a white pawn and a black pawn differ by
/// almost nothing, because the glyph's own shading swallows the fill colour.
/// Drawing them ourselves fixes that and is also what gives the app its look.
///
/// The style is deliberately chunky — a moulded, clay-toy silhouette rather
/// than fine Staunton detail. Fine detail disappears at 40 logical pixels; mass
/// and a clear outline survive it.
///
/// Every path is authored in a 100x100 box with the piece standing on the
/// bottom edge, then scaled. Keeping one coordinate space means the pieces sit
/// at consistent heights beside each other.
class ClayPiece extends StatelessWidget {
  const ClayPiece({
    super.key,
    required this.role,
    required this.side,
    this.size = 64,
    this.shadow = true,
    this.style,
  });

  final Role role;
  final Side side;
  final double size;

  /// How to shade these paths. Null is the moulded treatment.
  ///
  /// Which SET is in use is decided above this, by `PieceSets`; this only
  /// picks between the two ways of drawing the same paths.
  final PieceRendering? style;

  /// The contact shadow beneath the base. Wanted on a pedestal, unwanted on a
  /// crowded board where sixteen of them would turn the squares muddy.
  final bool shadow;

  @override
  Widget build(BuildContext context) {
    final chosen = style ?? PieceRendering.moulded;
    return SizedBox.square(
      dimension: size,
      child: CustomPaint(
        painter: _ClayPainter(
          role: role,
          side: side,
          shadow: shadow && chosen == PieceRendering.moulded,
          flat: chosen == PieceRendering.flat,
        ),
        isComplex: chosen == PieceRendering.moulded,
        willChange: false,
      ),
    );
  }
}

// The two clay bodies. Light is warm and off-white so it never disappears into
// a light square; dark is green-black rather than neutral so it belongs to the
// board's own family.
const _lightBody = Color(0xFFF4F1E8);
const _lightHigh = Color(0xFFFFFFFF);
const _lightLow = Color(0xFFC9C4B4);
const _lightEdge = Color(0xFF6E6A5E);

const _darkBody = Color(0xFF33463C);
const _darkHigh = Color(0xFF5E7A69);
const _darkLow = Color(0xFF16211C);
const _darkEdge = Color(0xFF0B120F);

class _ClayPainter extends CustomPainter {
  _ClayPainter({
    required this.role,
    required this.side,
    required this.shadow,
    this.flat = false,
  });

  final Role role;
  final Side side;
  final bool shadow;

  /// Flat silhouettes: one fill, one outline, no shading at all.
  ///
  /// Not a lesser version of the moulded set. Shading is what makes a piece
  /// look like an object, and it is also what makes it slower to identify: at
  /// forty pixels a flat shape reads in one glance where a lit one has to be
  /// resolved first. Plenty of strong players prefer exactly this, which is
  /// why it is a choice rather than a fallback.
  final bool flat;

  @override
  void paint(Canvas canvas, Size size) {
    final scale = size.width / 100.0;
    canvas.save();
    canvas.scale(scale);

    final light = side == Side.white;
    final body = light ? _lightBody : _darkBody;
    final high = light ? _lightHigh : _darkHigh;
    final low = light ? _lightLow : _darkLow;
    final edge = light ? _lightEdge : _darkEdge;

    if (flat) {
      _paintFlat(canvas, body, edge);
      canvas.restore();
      return;
    }

    if (shadow) {
      // Contact shadow: an ellipse under the base, offset down-right because
      // the light sits upper-left. It is what makes the piece stand rather
      // than float.
      canvas.drawOval(
        Rect.fromCenter(center: const Offset(52, 96), width: 62, height: 13),
        Paint()
          ..color = const Color(0x33000000)
          ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 5),
      );
    }

    final path = _pathFor(role);

    // Body: a diagonal gradient standing in for a single upper-left light.
    canvas.drawPath(
      path,
      Paint()
        ..shader = LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: [high, body, low],
          stops: const [0.0, 0.45, 1.0],
        ).createShader(const Rect.fromLTWH(12, 8, 76, 92)),
    );

    // Occlusion where the piece meets its own base, so the mass reads as solid.
    canvas.save();
    canvas.clipPath(path);
    canvas.drawRect(
      const Rect.fromLTWH(0, 74, 100, 26),
      Paint()
        ..shader = LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [low.withValues(alpha: 0), low.withValues(alpha: 0.55)],
        ).createShader(const Rect.fromLTWH(0, 74, 100, 26)),
    );

    // Specular: a soft blob on the upper left of the mass.
    canvas.drawCircle(
      const Offset(38, 34),
      20,
      Paint()
        ..shader =
            RadialGradient(
              colors: [
                high.withValues(alpha: light ? 0.85 : 0.5),
                high.withValues(alpha: 0),
              ],
            ).createShader(
              Rect.fromCircle(center: const Offset(38, 34), radius: 20),
            ),
    );
    canvas.restore();

    // Outline last, so the piece holds its shape against any square colour.
    canvas.drawPath(
      path,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.6
        ..strokeJoin = StrokeJoin.round
        ..color = edge,
    );

    canvas.restore();
  }

  /// One fill and one outline.
  ///
  /// The outline is heavier than the moulded set's because it is now the only
  /// thing separating a dark piece from a dark square: with the gradient gone,
  /// a thin edge lets the two merge.
  void _paintFlat(Canvas canvas, Color body, Color edge) {
    final path = _pathFor(role);
    canvas.drawPath(path, Paint()..color = body);
    canvas.drawPath(
      path,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 3.4
        ..strokeJoin = StrokeJoin.round
        ..color = edge,
    );
  }

  @override
  bool shouldRepaint(_ClayPainter old) =>
      old.role != role ||
      old.side != side ||
      old.shadow != shadow ||
      old.flat != flat;

  // ---- silhouettes ------------------------------------------------------

  Path _pathFor(Role role) => switch (role) {
    Role.pawn => _pawn(),
    Role.knight => _knight(),
    Role.bishop => _bishop(),
    Role.rook => _rook(),
    Role.queen => _queen(),
    Role.king => kingPiece(),
  };

  /// The base every piece stands on: a splayed foot with a collar above it.
  Path _pawn() {
    final p = Path();
    _addFoot(p);
    // Stem, flaring into the foot.
    p.moveTo(38, 80);
    p.cubicTo(39, 68, 43, 62, 44, 56);
    p.lineTo(56, 56);
    p.cubicTo(57, 62, 61, 68, 62, 80);
    p.close();
    // Collar and head.
    p.addOval(
      Rect.fromCenter(center: const Offset(50, 55), width: 32, height: 11),
    );
    p.addOval(Rect.fromCircle(center: const Offset(50, 37), radius: 16));
    return p;
  }

  Path _rook() {
    final p = Path();
    _addFoot(p);
    // Tapered tower.
    p.moveTo(36, 80);
    p.lineTo(38, 44);
    p.lineTo(62, 44);
    p.lineTo(64, 80);
    p.close();
    // Flared cornice.
    p.addRRect(
      RRect.fromRectAndRadius(
        const Rect.fromLTWH(30, 34, 40, 11),
        const Radius.circular(3),
      ),
    );
    // Battlements: four merlons, the gaps are what make a rook a rook.
    for (final x in [30.0, 41.0, 52.0, 63.0]) {
      p.addRRect(
        RRect.fromRectAndRadius(
          Rect.fromLTWH(x, 20, 7.5, 15),
          const Radius.circular(1.5),
        ),
      );
    }
    return p;
  }

  Path _bishop() {
    final p = Path();
    _addFoot(p);
    p.moveTo(38, 80);
    p.cubicTo(39, 70, 43, 66, 44, 60);
    p.lineTo(56, 60);
    p.cubicTo(57, 66, 61, 70, 62, 80);
    p.close();
    p.addOval(
      Rect.fromCenter(center: const Offset(50, 60), width: 30, height: 10),
    );
    // Mitre: wider than it is tall through the shoulders, which is what stops
    // it reading as a thumb. The first version was a narrow teardrop and that
    // is exactly what it looked like.
    final mitre = Path()
      ..moveTo(50, 15)
      ..cubicTo(68, 26, 74, 42, 64, 51)
      // Drawn in to a waist before the collar. Without that pinch the mitre
      // runs straight into the collar and the whole piece reads as one hooded
      // figure rather than a hat on a stem.
      ..cubicTo(58, 55, 42, 55, 36, 51)
      ..cubicTo(26, 42, 32, 26, 50, 15)
      ..close();
    p.addPath(mitre, Offset.zero);
    // The slit. A mitre without it is just a teardrop, and this is the one
    // detail that separates a bishop from a pawn at a glance -- so it has to
    // be big enough to survive being drawn at forty pixels.
    final slit = Path()
      ..addRRect(
        RRect.fromRectAndRadius(
          const Rect.fromLTWH(-4.0, -15, 8.0, 30),
          const Radius.circular(4.0),
        ),
      );
    p.addPath(
      slit.transform(
        (Matrix4.identity()
              ..translateByDouble(56.0, 34.0, 0.0, 1.0)
              ..rotateZ(0.6))
            .storage,
      ),
      Offset.zero,
    );
    // Finial.
    p.addOval(Rect.fromCircle(center: const Offset(50, 11), radius: 6));
    p.fillType = PathFillType.evenOdd;
    return p;
  }

  Path _queen() {
    final p = Path();
    _addFoot(p);
    p.moveTo(38, 80);
    p.cubicTo(40, 70, 43, 64, 44, 58);
    p.lineTo(56, 58);
    p.cubicTo(57, 64, 60, 70, 62, 80);
    p.close();
    p.addOval(
      Rect.fromCenter(center: const Offset(50, 57), width: 36, height: 12),
    );
    // Crown: a flared cup.
    final crown = Path()
      ..moveTo(33, 52)
      ..lineTo(28, 26)
      ..lineTo(72, 26)
      ..lineTo(67, 52)
      ..close();
    p.addPath(crown, Offset.zero);
    // Five points, the queen's tell.
    for (var i = 0; i < 5; i++) {
      final x = 30.0 + i * 10.0;
      p.addOval(
        Rect.fromCircle(center: Offset(x, 22 - (i == 2 ? 5 : 0)), radius: 5),
      );
    }
    return p;
  }

  Path _knight() {
    final p = Path();
    _addFoot(p, top: 74);
    p.addPath(_knightHead(), Offset.zero);
    p.fillType = PathFillType.evenOdd;
    return p;
  }
}

/// The base every piece stands on.
void _addFoot(Path p, {double top = 78}) {
  p.moveTo(22, 92);
  p.cubicTo(22, 84, 30, 84, 33, top + 2);
  p.lineTo(67, top + 2);
  p.cubicTo(70, 84, 78, 84, 78, 92);
  p.cubicTo(78, 95, 74, 96, 68, 96);
  p.lineTo(32, 96);
  p.cubicTo(26, 96, 22, 95, 22, 92);
  p.close();
}

/// The king, whole: base, stem, collar, crown and cross.
///
/// Public because the app's mark is this exact shape — see `KingMark` in
/// `features/branding/app_icon.dart`. Sharing the path rather than drawing a
/// second king is what stops the icon drifting from the piece on the board.
///
/// Unlike the knight, the mark keeps its base. A knight is read from its head
/// alone and a plinth only adds a shape to lose; a king is read from the whole
/// Staunton column, and cropping it to the crown leaves something closer to a
/// bishop.
Path kingPiece() {
  final p = Path();
  _addFoot(p);
  p.moveTo(38, 80);
  p.cubicTo(40, 70, 43, 64, 44, 58);
  p.lineTo(56, 58);
  p.cubicTo(57, 64, 60, 70, 62, 80);
  p.close();
  p.addOval(
    Rect.fromCenter(center: const Offset(50, 57), width: 36, height: 12),
  );
  final crown = Path()
    ..moveTo(33, 52)
    ..cubicTo(30, 40, 32, 32, 36, 28)
    ..lineTo(64, 28)
    ..cubicTo(68, 32, 70, 40, 67, 52)
    ..close();
  p.addPath(crown, Offset.zero);
  // Cross: the one piece you can name from across a room.
  p.addRRect(
    RRect.fromRectAndRadius(
      const Rect.fromLTWH(46, 4, 8, 26),
      const Radius.circular(2),
    ),
  );
  p.addRRect(
    RRect.fromRectAndRadius(
      const Rect.fromLTWH(38, 12, 24, 8),
      const Radius.circular(2),
    ),
  );
  return p;
}

/// The knight's head and neck, without its base, in the same 100x100 box.
Path _knightHead() {
  final p = Path();

  // A carved chess knight, facing left.
  //
  // Five passes, and each earlier one read as a wolf for a reason worth
  // writing down, because they are not the ones you would guess:
  //
  //   * NO MANE. Nothing canine has one, and its absence was doing more
  //     damage than any proportion. It is notched down the crest here.
  //   * A POINTED SNOUT. Every predator has one. A horse's nose is blunt,
  //     ending in a near-vertical face, and that single edge does more work
  //     than the length of the muzzle.
  //   * A JAW FLUSH WITH THE NOSE. A wolf's profile is one wedge. A horse's
  //     nose OVERHANGS its chin, so the lower jaw steps back under it, and
  //     that step is most of what the eye is reading.
  //   * A DOMED SKULL WITH SPLAYED EARS. The forehead is nearly flat between
  //     the brow and the poll; the ears are small, close and near-parallel,
  //     with a deep notch between them.
  final head = Path()
    // Front of the neck, rising from the base to the throat.
    ..moveTo(36, 78)
    ..cubicTo(33, 68, 32, 60, 34, 54)
    // The jaw: one smooth curve forward, no bulge. It ends SHORT of the
    // nose, which is what makes the muzzle overhang.
    ..cubicTo(29, 52, 23, 53, 19, 55)
    ..cubicTo(16, 56, 14, 55, 14, 52)
    // Up the front of the chin to the mouth line, set back under the nose.
    ..lineTo(12, 50)
    // The nose: a near-vertical blunt face, overhanging the chin.
    ..lineTo(7, 49)
    ..cubicTo(5, 48, 5, 44, 7, 42)
    // The bridge: one long, near-straight diagonal to the brow. Long is the
    // point -- roughly half the head, where a canid's is a third.
    ..cubicTo(18, 35, 32, 26, 42, 19)
    // A flat forehead rather than a dome.
    ..lineTo(49, 14)
    // One prominent near ear and a smaller far one set behind it, rather
    // than two equal spikes. That is what a carved knight actually has, and
    // two matching triangles read as a crest at small sizes -- which is
    // exactly where the piece has to be legible.
    ..lineTo(53, 2)
    ..lineTo(58, 15)
    ..lineTo(61, 9)
    ..lineTo(66, 19)
    // Over the poll and down a thick, arched crest.
    ..cubicTo(71, 25, 75, 37, 75, 47)
    // The mane, notched into the back of the neck.
    ..lineTo(69, 51)
    ..lineTo(75, 56)
    ..lineTo(69, 60)
    ..lineTo(74, 65)
    ..lineTo(68, 69)
    ..lineTo(72, 74)
    ..cubicTo(71, 76, 70, 77, 69, 78)
    ..close();
  p.addPath(head, Offset.zero);

  // Eye high on the skull and well back; nostril on the SIDE of the muzzle
  // near its end, where a horse's is, rather than at the tip.
  p.addOval(Rect.fromCircle(center: const Offset(44, 27), radius: 2.5));
  p.addOval(Rect.fromCircle(center: const Offset(15, 44), radius: 1.9));
  p.fillType = PathFillType.evenOdd;
  return p;
}

/// Which piece stands for each rung of the difficulty ladder.
///
/// Not material value — a king is a weak piece and the strongest opponent.
/// It is rank: the escalation reads correctly to anyone who has seen a chess
/// set, which is the only audience this needs to work for.
Role pieceForLevel(int level) => switch (level) {
  1 || 2 => Role.pawn,
  3 || 4 => Role.knight,
  5 => Role.bishop,
  6 => Role.rook,
  7 => Role.queen,
  _ => Role.king,
};

/// A piece standing on a single board square, lit from the upper left.
class PieceOnSquare extends StatelessWidget {
  const PieceOnSquare({
    super.key,
    required this.role,
    required this.side,
    required this.squareIsLight,
    this.size = 168,
    this.style,
  });

  final Role role;
  final Side side;
  final bool squareIsLight;
  final double size;

  /// How to shade these paths. Null is the moulded treatment.
  final PieceRendering? style;

  @override
  Widget build(BuildContext context) {
    return SizedBox.square(
      dimension: size,
      child: Stack(
        alignment: Alignment.center,
        children: [
          // The pedestal. Rotated a few degrees so it reads as a square seen
          // slightly off-axis rather than a flat card behind the piece.
          Transform.rotate(
            angle: -math.pi / 40,
            child: Container(
              width: size * 0.82,
              height: size * 0.82,
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(size * 0.06),
                gradient: LinearGradient(
                  begin: Alignment.topLeft,
                  end: Alignment.bottomRight,
                  colors: squareIsLight
                      ? const [Color(0xFFF0F2EA), Color(0xFFD5D9CA)]
                      : const [Color(0xFF5E8C71), Color(0xFF3D6350)],
                ),
                boxShadow: const [
                  BoxShadow(
                    color: Color(0x40000000),
                    blurRadius: 24,
                    offset: Offset(0, 12),
                  ),
                ],
              ),
            ),
          ),
          Padding(
            padding: EdgeInsets.only(bottom: size * 0.04),
            child: ClayPiece(
              role: role,
              side: side,
              size: size * 0.72,
              style: style,
            ),
          ),
        ],
      ),
    );
  }
}
