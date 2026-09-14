import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../core/chess/moves.dart';
import '../../core/settings.dart';
import '../../core/sound.dart';
import '../../core/theme.dart';

/// An interactive chess board.
///
/// Supports both input styles at once — drag a piece, or tap origin then
/// destination — because forcing one annoys half your players. All rules come
/// from [dartchess]; this widget renders and collects intent, and never decides
/// legality on its own.
class ChessBoard extends StatefulWidget {
  const ChessBoard({
    super.key,
    required this.position,
    required this.onMove,
    this.lastMove,
    this.orientation = Side.white,
    this.interactive = true,
    this.palette = BoardPalette.tournament,
    this.hint,
    this.reveal,
    this.showThreats = false,
  });

  final Position position;
  final ValueChanged<NormalMove> onMove;
  final NormalMove? lastMove;
  final Side orientation;
  final bool interactive;
  final BoardPalette palette;

  /// A suggested move, drawn as a solid arrow: "play this".
  final NormalMove? hint;

  /// A move that *was* best last turn, drawn as a faded dashed arrow with a
  /// ghost of the piece on the square it should have gone to: "this is what
  /// you missed". Deliberately nothing like [hint] — drawn the same way, the
  /// coach's verdict on the last move reads as an instruction for this one,
  /// which is exactly the confusion it caused.
  final NormalMove? reveal;

  /// Shade every square the side NOT to move attacks.
  final bool showThreats;

  @override
  State<ChessBoard> createState() => _ChessBoardState();
}

class _ChessBoardState extends State<ChessBoard> {
  Square? _selected;
  Set<Square> _dests = const {};

  Square? _dragFrom;
  Offset? _dragAt;

  /// The square the finger actually went down on.
  ///
  /// onPanStart does NOT report that position — it reports where the recogniser
  /// accepted the drag, which is only after the touch slop has been consumed.
  /// On phone-sized squares that is often the neighbouring square, so trusting
  /// it picks up the wrong piece.
  Square? _downSquare;

  Map<Square, Set<Square>> _legal = const {};

  @override
  void initState() {
    super.initState();
    _recomputeLegalMoves();
  }

  @override
  void didUpdateWidget(ChessBoard old) {
    super.didUpdateWidget(old);
    if (old.position != widget.position) {
      _recomputeLegalMoves();
      _clearSelection();
    }
  }

  void _recomputeLegalMoves() {
    _legal = makeLegalMoves(
      widget.position,
      includeAlternateCastlingMoves: true,
    );
  }

  void _clearSelection() {
    _selected = null;
    _dests = const {};
    _dragFrom = null;
    _dragAt = null;
    _downSquare = null;
  }

  /// Destinations to draw for [from], with the Chess960 rook-square castling
  /// forms removed so the marker lands on g1/c1 where a player expects it,
  /// not on top of their own rook.
  Set<Square> _destinationsFor(Square from) {
    final all = _legal[from] ?? const <Square>{};
    if (widget.position.board.roleAt(from) != Role.king) return all;
    return all.where((to) => !_isRookSquareCastle(from, to)).toSet();
  }

  static bool _isRookSquareCastle(Square from, Square to) {
    if (from == Square.e1) return to == Square.a1 || to == Square.h1;
    if (from == Square.e8) return to == Square.a8 || to == Square.h8;
    return false;
  }

  /// Dropping a king onto its own rook is how some players castle. Accept it
  /// and translate to the standard king target.
  Square _resolveCastleTarget(Square from, Square to) {
    if (widget.position.board.roleAt(from) != Role.king) return to;
    if (from == Square.e1 && to == Square.h1) return Square.g1;
    if (from == Square.e1 && to == Square.a1) return Square.c1;
    if (from == Square.e8 && to == Square.h8) return Square.g8;
    if (from == Square.e8 && to == Square.a8) return Square.c8;
    return to;
  }

  bool _isOwnPiece(Square sq) {
    final piece = widget.position.board.pieceAt(sq);
    return piece != null && piece.color == widget.position.turn;
  }

  // ---- coordinate mapping -------------------------------------------------

  Offset _topLeftOf(Square sq, double side) {
    final file = sq.value & 7;
    final rank = sq.value >> 3;
    final col = widget.orientation == Side.white ? file : 7 - file;
    final row = widget.orientation == Side.white ? 7 - rank : rank;
    return Offset(col * side, row * side);
  }

  Square? _squareAt(Offset local, double side) {
    if (local.dx < 0 || local.dy < 0) return null;
    final col = (local.dx / side).floor();
    final row = (local.dy / side).floor();
    if (col < 0 || col > 7 || row < 0 || row > 7) return null;
    final file = widget.orientation == Side.white ? col : 7 - col;
    final rank = widget.orientation == Side.white ? 7 - row : row;
    return Square(rank * 8 + file);
  }

  // ---- interaction --------------------------------------------------------

  void _select(Square sq) {
    setState(() {
      _selected = sq;
      _dests = _destinationsFor(sq);
    });
  }

  void _onTapDown(TapDownDetails d, double side) {
    if (!widget.interactive) return;
    final sq = _squareAt(d.localPosition, side);
    if (sq == null) return;

    final selected = _selected;
    if (selected != null && _dests.contains(sq)) {
      _attemptMove(selected, sq);
      return;
    }
    if (_isOwnPiece(sq)) {
      _select(sq);
    } else {
      // Tapping a square this piece cannot reach is a rejected move, not just
      // a deselection — say so, quietly.
      if (selected != null) _rejected();
      setState(_clearSelection);
    }
  }

  void _onPanDown(DragDownDetails d, double side) {
    _downSquare = _squareAt(d.localPosition, side);
  }

  void _onPanStart(DragStartDetails d, double side) {
    if (!widget.interactive) return;
    // Deliberately the pointer-down square, not d.localPosition. See _downSquare.
    final sq = _downSquare ?? _squareAt(d.localPosition, side);
    if (sq == null || !_isOwnPiece(sq)) return;
    setState(() {
      _selected = sq;
      _dests = _destinationsFor(sq);
      _dragFrom = sq;
      _dragAt = d.localPosition;
    });
  }

  void _onPanUpdate(DragUpdateDetails d) {
    if (_dragFrom == null) return;
    setState(() => _dragAt = d.localPosition);
  }

  void _onPanEnd(DragEndDetails d, double side) {
    final from = _dragFrom;
    if (from == null) {
      setState(_clearSelection);
      return;
    }
    // Trust the gesture system's drop point over our own tracking: a drag made
    // of a single large move fires onPanStart without any onPanUpdate, which
    // would otherwise leave _dragAt back at the origin square.
    final at = d.localPosition != Offset.zero ? d.localPosition : _dragAt;
    if (at == null) {
      setState(_clearSelection);
      return;
    }
    final to = _squareAt(at, side);
    // Keep the selection on a failed drop so the player can finish with a tap
    // rather than starting over.
    setState(() {
      _dragFrom = null;
      _dragAt = null;
    });
    if (to != null &&
        (_dests.contains(to) || _resolveCastleTarget(from, to) != to)) {
      _attemptMove(from, to);
    }
  }

  void _rejected() {
    HapticFeedback.lightImpact();
    Sounds.instance.play(Sfx.illegal);
  }

  Future<void> _attemptMove(Square from, Square rawTo) async {
    final to = _resolveCastleTarget(from, rawTo);
    final role = widget.position.board.roleAt(from);
    final promotes = role == Role.pawn && (to.value >= 56 || to.value < 8);

    Role? promotion;
    if (promotes) {
      promotion = await _askPromotion();
      if (promotion == null) {
        setState(_clearSelection);
        return;
      }
    }
    setState(_clearSelection);
    widget.onMove(NormalMove(from: from, to: to, promotion: promotion));
  }

  Future<Role?> _askPromotion() {
    final side = widget.position.turn;
    return showDialog<Role>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Promote to'),
        content: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            for (final role in const [
              Role.queen,
              Role.rook,
              Role.bishop,
              Role.knight,
            ])
              IconButton(
                iconSize: 44,
                tooltip: role.name,
                onPressed: () => Navigator.of(ctx).pop(role),
                icon: Settings.instance.pieceSet.piece(
                  role,
                  side,
                  size: 44,
                  shadow: false,
                ),
              ),
          ],
        ),
      ),
    );
  }

  // ---- painting -----------------------------------------------------------

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
      builder: (context, constraints) {
        final board = constraints.biggest.shortestSide;
        final side = board / 8;
        final dragFrom = _dragFrom;

        return Semantics(
          // A screen-reader user cannot see the board, so the board has to say
          // what it is: whose turn it is, what just happened, and whether they
          // are in check.
          //
          // container: true is load-bearing — without it this annotation is
          // merged into the descendants' nodes and no node carries the label.
          container: true,
          label: 'Chess board',
          value: _describePosition(),
          child: SizedBox(
            width: board,
            height: board,
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTapDown: (d) => _onTapDown(d, side),
              onPanDown: (d) => _onPanDown(d, side),
              onPanStart: (d) => _onPanStart(d, side),
              onPanUpdate: _onPanUpdate,
              onPanEnd: (d) => _onPanEnd(d, side),
              child: Stack(
                children: [
                  CustomPaint(
                    size: Size.square(board),
                    painter: _BoardPainter(
                      palette: widget.palette,
                      orientation: widget.orientation,
                      lastMove: widget.lastMove,
                      selected: _selected,
                      checkedKing: _checkedKingSquare(),
                    ),
                  ),
                  for (final entry in _piecesToDraw(dragFrom))
                    AnimatedPositioned(
                      key: ValueKey(entry.$1.value),
                      duration: const Duration(milliseconds: 130),
                      curve: Curves.easeOutCubic,
                      left: _topLeftOf(entry.$1, side).dx,
                      top: _topLeftOf(entry.$1, side).dy,
                      width: side,
                      height: side,
                      child: IgnorePointer(
                        child: Settings.instance.pieceSet.piece(
                          entry.$2.role,
                          entry.$2.color,
                          size: side,
                          // Sixteen contact shadows would turn the squares
                          // muddy; the board reads better flat.
                          shadow: false,
                        ),
                      ),
                    ),
                  if (widget.showThreats)
                    CustomPaint(
                      size: Size.square(board),
                      painter: _ThreatPainter(
                        colour: widget.palette.threat,
                        threatened: attackedSquares(
                          widget.position,
                          widget.position.turn.opposite,
                        ),
                        topLeftOf: (sq) => _topLeftOf(sq, side),
                        side: side,
                      ),
                    ),
                  CustomPaint(
                    size: Size.square(board),
                    painter: _HintPainter(
                      palette: widget.palette,
                      dests: _dests,
                      board: widget.position.board,
                      topLeftOf: (sq) => _topLeftOf(sq, side),
                      side: side,
                    ),
                  ),
                  if (widget.reveal case final reveal?) ...[
                    CustomPaint(
                      size: Size.square(board),
                      painter: _RevealPainter(
                        colour: widget.palette.arrow.withValues(alpha: 0.45),
                        from:
                            _topLeftOf(reveal.from, side) +
                            Offset(side / 2, side / 2),
                        to:
                            _topLeftOf(reveal.to, side) +
                            Offset(side / 2, side / 2),
                        side: side,
                      ),
                    ),
                    if (widget.position.board.pieceAt(reveal.from)
                        case final piece?)
                      Positioned(
                        left: _topLeftOf(reveal.to, side).dx,
                        top: _topLeftOf(reveal.to, side).dy,
                        width: side,
                        height: side,
                        child: IgnorePointer(
                          child: ExcludeSemantics(
                            child: Opacity(
                              opacity: 0.38,
                              child: Settings.instance.pieceSet.piece(
                                piece.role,
                                piece.color,
                                size: side,
                                shadow: false,
                              ),
                            ),
                          ),
                        ),
                      ),
                  ],
                  if (widget.hint != null)
                    CustomPaint(
                      size: Size.square(board),
                      painter: _ArrowPainter(
                        colour: widget.palette.arrow,
                        from:
                            _topLeftOf(widget.hint!.from, side) +
                            Offset(side / 2, side / 2),
                        to:
                            _topLeftOf(widget.hint!.to, side) +
                            Offset(side / 2, side / 2),
                        side: side,
                      ),
                    ),
                  if (dragFrom != null && _dragAt != null)
                    Positioned(
                      left: _dragAt!.dx - side * 0.6,
                      top: _dragAt!.dy - side * 0.6,
                      width: side * 1.2,
                      height: side * 1.2,
                      child: IgnorePointer(
                        // Lifted off the board, so here the contact shadow is
                        // exactly right.
                        child: Settings.instance.pieceSet.piece(
                          widget.position.board.roleAt(dragFrom)!,
                          widget.position.board.pieceAt(dragFrom)!.color,
                          size: side * 1.2,
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }

  String _describePosition() {
    final mover = widget.position.turn == Side.white ? 'White' : 'Black';
    final parts = <String>['$mover to move'];
    final last = widget.lastMove;
    if (last != null) {
      parts.add('last move ${last.from.name} to ${last.to.name}');
    }
    if (widget.position.isCheck) parts.add('check');
    return parts.join(', ');
  }

  /// Every piece except the one currently under the finger, which is drawn
  /// separately so it can float above the board.
  List<(Square, Piece)> _piecesToDraw(Square? dragFrom) {
    final out = <(Square, Piece)>[];
    for (var i = 0; i < 64; i++) {
      final sq = Square(i);
      if (sq == dragFrom) continue;
      final piece = widget.position.board.pieceAt(sq);
      if (piece != null) out.add((sq, piece));
    }
    return out;
  }

  Square? _checkedKingSquare() {
    if (!widget.position.isCheck) return null;
    return widget.position.board.kingOf(widget.position.turn);
  }
}

class _BoardPainter extends CustomPainter {
  _BoardPainter({
    required this.palette,
    required this.orientation,
    required this.lastMove,
    required this.selected,
    required this.checkedKing,
  });

  final BoardPalette palette;
  final Side orientation;
  final NormalMove? lastMove;
  final Square? selected;
  final Square? checkedKing;

  @override
  void paint(Canvas canvas, Size size) {
    final side = size.width / 8;
    final labels = TextPainter(textDirection: TextDirection.ltr);

    for (var i = 0; i < 64; i++) {
      final sq = Square(i);
      final file = i & 7;
      final rank = i >> 3;
      final col = orientation == Side.white ? file : 7 - file;
      final row = orientation == Side.white ? 7 - rank : rank;
      final rect = Rect.fromLTWH(col * side, row * side, side, side);

      final isLight = (file + rank).isOdd;
      canvas.drawRect(
        rect,
        Paint()..color = isLight ? palette.light : palette.dark,
      );

      if (sq == lastMove?.from || sq == lastMove?.to) {
        canvas.drawRect(rect, Paint()..color = palette.lastMove);
      }
      if (sq == selected) {
        canvas.drawRect(rect, Paint()..color = palette.selected);
      }
      if (sq == checkedKing) {
        canvas.drawCircle(
          rect.center,
          side * 0.48,
          Paint()
            ..shader =
                RadialGradient(
                  colors: [palette.check, palette.check.withValues(alpha: 0)],
                ).createShader(
                  Rect.fromCircle(center: rect.center, radius: side * 0.48),
                ),
        );
      }

      // Coordinates on the outer edges only, in the opposite square colour.
      final labelColour = isLight
          ? palette.coordinateOnLight
          : palette.coordinateOnDark;
      if (row == 7) {
        _label(
          canvas,
          labels,
          sq.name[0],
          labelColour,
          side,
          Offset(rect.right - side * 0.26, rect.bottom - side * 0.28),
        );
      }
      if (col == 0) {
        _label(
          canvas,
          labels,
          sq.name[1],
          labelColour,
          side,
          Offset(rect.left + side * 0.06, rect.top + side * 0.04),
        );
      }
    }
  }

  void _label(
    Canvas canvas,
    TextPainter tp,
    String text,
    Color colour,
    double side,
    Offset at,
  ) {
    tp
      ..text = TextSpan(
        text: text,
        style: TextStyle(
          color: colour,
          fontSize: side * 0.2,
          fontWeight: FontWeight.w600,
        ),
      )
      ..layout();
    tp.paint(canvas, at);
  }

  @override
  bool shouldRepaint(_BoardPainter old) =>
      old.lastMove != lastMove ||
      old.selected != selected ||
      old.checkedKing != checkedKing ||
      old.orientation != orientation;
}

class _HintPainter extends CustomPainter {
  _HintPainter({
    required this.palette,
    required this.dests,
    required this.board,
    required this.topLeftOf,
    required this.side,
  });

  final BoardPalette palette;
  final Set<Square> dests;
  final Board board;
  final Offset Function(Square) topLeftOf;
  final double side;

  @override
  void paint(Canvas canvas, Size size) {
    final paint = Paint()..color = palette.hint;
    for (final sq in dests) {
      final centre = topLeftOf(sq) + Offset(side / 2, side / 2);
      if (board.pieceAt(sq) != null) {
        // Captures get a ring around the piece rather than a dot on top of it.
        canvas.drawCircle(
          centre,
          side * 0.44,
          paint
            ..style = PaintingStyle.stroke
            ..strokeWidth = side * 0.08,
        );
        paint.style = PaintingStyle.fill;
      } else {
        canvas.drawCircle(centre, side * 0.16, paint);
      }
    }
  }

  @override
  bool shouldRepaint(_HintPainter old) =>
      old.dests != dests || old.side != side;
}

/// Shades every square the opponent attacks.
class _ThreatPainter extends CustomPainter {
  _ThreatPainter({
    required this.colour,
    required this.threatened,
    required this.topLeftOf,
    required this.side,
  });

  final Color colour;
  final SquareSet threatened;
  final Offset Function(Square) topLeftOf;
  final double side;

  @override
  void paint(Canvas canvas, Size size) {
    final paint = Paint()..color = colour;
    for (final square in threatened.squares) {
      canvas.drawRect(topLeftOf(square) & Size(side, side), paint);
    }
  }

  @override
  bool shouldRepaint(_ThreatPainter old) =>
      old.threatened != threatened || old.side != side;
}

/// Draws the suggested move as an arrow.
class _ArrowPainter extends CustomPainter {
  _ArrowPainter({
    required this.colour,
    required this.from,
    required this.to,
    required this.side,
  });

  final Color colour;
  final Offset from;
  final Offset to;
  final double side;

  @override
  void paint(Canvas canvas, Size size) {
    final direction = to - from;
    final length = direction.distance;
    if (length < 1) return;

    final unit = direction / length;
    final head = side * 0.34;
    // Stop the shaft short so it meets the base of the head rather than
    // poking through its tip.
    final shaftEnd = to - unit * head;

    final paint = Paint()
      ..color = colour
      ..strokeWidth = side * 0.14
      ..strokeCap = StrokeCap.round
      ..style = PaintingStyle.stroke;
    canvas.drawLine(from + unit * (side * 0.25), shaftEnd, paint);

    final normal = Offset(-unit.dy, unit.dx);
    final path = Path()
      ..moveTo(to.dx, to.dy)
      ..lineTo(
        shaftEnd.dx + normal.dx * head * 0.5,
        shaftEnd.dy + normal.dy * head * 0.5,
      )
      ..lineTo(
        shaftEnd.dx - normal.dx * head * 0.5,
        shaftEnd.dy - normal.dy * head * 0.5,
      )
      ..close();
    canvas.drawPath(path, Paint()..color = colour);
  }

  @override
  bool shouldRepaint(_ArrowPainter old) =>
      old.from != from || old.to != to || old.colour != colour;
}

/// Draws what was best last move: a thin dashed line, faded, with a small
/// open head. Everything about it is quieter than [_ArrowPainter], on
/// purpose — it is a footnote to the last move, not a prompt for this one.
class _RevealPainter extends CustomPainter {
  _RevealPainter({
    required this.colour,
    required this.from,
    required this.to,
    required this.side,
  });

  final Color colour;
  final Offset from;
  final Offset to;
  final double side;

  @override
  void paint(Canvas canvas, Size size) {
    final direction = to - from;
    final length = direction.distance;
    if (length < 1) return;
    final unit = direction / length;

    final paint = Paint()
      ..color = colour
      ..strokeWidth = side * 0.07
      ..strokeCap = StrokeCap.round
      ..style = PaintingStyle.stroke;

    // Start clear of the piece and stop clear of the ghost, so neither is
    // drawn over.
    final start = from + unit * (side * 0.3);
    final end = to - unit * (side * 0.34);
    final dash = side * 0.16;
    final gap = side * 0.11;
    var at = 0.0;
    final span = (end - start).distance;
    while (at < span) {
      final a = start + unit * at;
      final b = start + unit * (at + dash).clamp(0.0, span);
      canvas.drawLine(a, b, paint);
      at += dash + gap;
    }

    // An open chevron rather than a filled head: it points without pushing.
    final head = side * 0.2;
    final normal = Offset(-unit.dy, unit.dx);
    final tip = end + unit * (side * 0.06);
    canvas.drawLine(tip, tip - unit * head + normal * head * 0.6, paint);
    canvas.drawLine(tip, tip - unit * head - normal * head * 0.6, paint);
  }

  @override
  bool shouldRepaint(_RevealPainter old) =>
      old.from != from || old.to != to || old.colour != colour;
}
