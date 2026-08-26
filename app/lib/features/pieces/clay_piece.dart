import 'dart:math' as math;

import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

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
  });

  final Role role;
  final Side side;
  final double size;

  /// The contact shadow beneath the base. Wanted on a pedestal, unwanted on a
  /// crowded board where sixteen of them would turn the squares muddy.
  final bool shadow;

  @override
  Widget build(BuildContext context) {
    return SizedBox.square(
      dimension: size,
      child: CustomPaint(
        painter: _ClayPainter(role: role, side: side, shadow: shadow),
        isComplex: true,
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
  _ClayPainter({required this.role, required this.side, required this.shadow});

  final Role role;
  final Side side;
  final bool shadow;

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
        ..shader = RadialGradient(
          colors: [high.withValues(alpha: light ? 0.85 : 0.5), high.withValues(alpha: 0)],
        ).createShader(Rect.fromCircle(center: const Offset(38, 34), radius: 20)),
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

  @override
  bool shouldRepaint(_ClayPainter old) =>
      old.role != role || old.side != side || old.shadow != shadow;

  // ---- silhouettes ------------------------------------------------------

  Path _pathFor(Role role) => switch (role) {
        Role.pawn => _pawn(),
        Role.knight => _knight(),
        Role.bishop => _bishop(),
        Role.rook => _rook(),
        Role.queen => _queen(),
        Role.king => _king(),
      };

  /// The base every piece stands on: a splayed foot with a collar above it.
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

  Path _pawn() {
    final p = Path();
    _addFoot(p);
    // Stem, flaring into the foot.
    p.moveTo(40, 80);
    p.cubicTo(41, 68, 44, 62, 45, 56);
    p.lineTo(55, 56);
    p.cubicTo(56, 62, 59, 68, 60, 80);
    p.close();
    // Collar and head.
    p.addOval(Rect.fromCenter(center: const Offset(50, 55), width: 30, height: 11));
    p.addOval(Rect.fromCircle(center: const Offset(50, 38), radius: 15));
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
    p.addRRect(RRect.fromRectAndRadius(
      const Rect.fromLTWH(30, 34, 40, 11),
      const Radius.circular(3),
    ));
    // Battlements: four merlons, the gaps are what make a rook a rook.
    for (final x in [30.0, 41.0, 52.0, 63.0]) {
      p.addRRect(RRect.fromRectAndRadius(
        Rect.fromLTWH(x, 20, 7.5, 15),
        const Radius.circular(1.5),
      ));
    }
    return p;
  }

  Path _bishop() {
    final p = Path();
    _addFoot(p);
    p.moveTo(40, 80);
    p.cubicTo(41, 70, 44, 66, 45, 60);
    p.lineTo(55, 60);
    p.cubicTo(56, 66, 59, 70, 60, 80);
    p.close();
    p.addOval(Rect.fromCenter(center: const Offset(50, 59), width: 32, height: 11));
    // Mitre: a teardrop with the characteristic slit.
    final mitre = Path()
      ..moveTo(50, 14)
      ..cubicTo(63, 26, 68, 40, 65, 52)
      ..cubicTo(60, 57, 40, 57, 35, 52)
      ..cubicTo(32, 40, 37, 26, 50, 14)
      ..close();
    p.addPath(mitre, Offset.zero);
    // The slit. A mitre without it is just a teardrop, and this is the one
    // detail that separates a bishop from a pawn at a glance.
    final slit = Path()
      ..addRRect(RRect.fromRectAndRadius(
        const Rect.fromLTWH(-3.2, -11, 6.4, 22),
        const Radius.circular(3.2),
      ));
    p.addPath(
      slit.transform((Matrix4.identity()
            ..translateByDouble(56.0, 34.0, 0.0, 1.0)
            ..rotateZ(0.5))
          .storage),
      Offset.zero,
    );
    // Finial.
    p.addOval(Rect.fromCircle(center: const Offset(50, 12), radius: 5));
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
    p.addOval(Rect.fromCenter(center: const Offset(50, 57), width: 36, height: 12));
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
      p.addOval(Rect.fromCircle(center: Offset(x, 22 - (i == 2 ? 5 : 0)), radius: 5));
    }
    return p;
  }

  Path _king() {
    final p = Path();
    _addFoot(p);
    p.moveTo(38, 80);
    p.cubicTo(40, 70, 43, 64, 44, 58);
    p.lineTo(56, 58);
    p.cubicTo(57, 64, 60, 70, 62, 80);
    p.close();
    p.addOval(Rect.fromCenter(center: const Offset(50, 57), width: 36, height: 12));
    final crown = Path()
      ..moveTo(33, 52)
      ..cubicTo(30, 40, 32, 32, 36, 28)
      ..lineTo(64, 28)
      ..cubicTo(68, 32, 70, 40, 67, 52)
      ..close();
    p.addPath(crown, Offset.zero);
    // Cross: the one piece you can name from across a room.
    p.addRRect(RRect.fromRectAndRadius(
      const Rect.fromLTWH(46, 4, 8, 26),
      const Radius.circular(2),
    ));
    p.addRRect(RRect.fromRectAndRadius(
      const Rect.fromLTWH(38, 12, 24, 8),
      const Radius.circular(2),
    ));
    return p;
  }

  Path _knight() {
    final p = Path();
    _addFoot(p, top: 74);
    // A horse's head in profile, facing left.
    //
    // Three things carry "horse" rather than "dog", and two earlier passes got
    // them wrong: the bridge of the muzzle is LONG and nearly straight, the jaw
    // is a deep mass sitting behind it, and the ears are close together and
    // both point up. Splayed ears and a short blunt snout read as a wolf, which
    // is exactly what the first two attempts produced.
    final head = Path()
      // Front of the neck, rising to the throat.
      ..moveTo(41, 76)
      ..cubicTo(38, 66, 36, 58, 37, 50)
      // The jaw, jutting forward.
      ..cubicTo(34, 47, 30, 45, 26, 44)
      // Underside of the muzzle, running out to the nose.
      ..cubicTo(20, 43, 14, 41, 11, 37)
      // Nose: small and rounded, not a ball.
      ..cubicTo(9, 34, 10, 30, 14, 29)
      // The bridge — the long, near-straight line back to the brow.
      ..cubicTo(19, 27, 24, 26, 28, 24)
      ..cubicTo(32, 21, 34, 17, 37, 13)
      ..cubicTo(39, 11, 42, 10, 44, 10)
      // Two ears, close together, both upright.
      ..lineTo(45, 2)
      ..lineTo(51, 11)
      ..lineTo(56, 4)
      ..lineTo(60, 15)
      // Mane down the back of the neck.
      ..cubicTo(67, 21, 71, 32, 70, 44)
      ..cubicTo(69, 56, 66, 68, 65, 76)
      ..close();
    p.addPath(head, Offset.zero);

    // Eye set high and well back — a low eye near the snout is the other thing
    // that makes a horse look canine. Both are punched through so they read as
    // recesses rather than marks painted on.
    p.addOval(Rect.fromCircle(center: const Offset(36, 22), radius: 2.6));
    p.addOval(Rect.fromCircle(center: const Offset(16, 33), radius: 2.0));
    p.fillType = PathFillType.evenOdd;
    return p;
  }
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
  });

  final Role role;
  final Side side;
  final bool squareIsLight;
  final double size;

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
            child: ClayPiece(role: role, side: side, size: size * 0.72),
          ),
        ],
      ),
    );
  }
}
