import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/theme.dart';

/// Unicode solid glyphs. The outline set (U+2654..) renders inconsistently
/// across platforms, so both colours use the solid glyphs and are distinguished
/// by fill and stroke instead. Placeholder until a real piece set is licensed.
const _glyphs = <Role, String>{
  Role.king: '♚',
  Role.queen: '♛',
  Role.rook: '♜',
  Role.bishop: '♝',
  Role.knight: '♞',
  Role.pawn: '♟',
};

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
  });

  final Position position;
  final ValueChanged<NormalMove> onMove;
  final NormalMove? lastMove;
  final Side orientation;
  final bool interactive;
  final BoardPalette palette;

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
    _legal = makeLegalMoves(widget.position, includeAlternateCastlingMoves: true);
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
    if (to != null && (_dests.contains(to) || _resolveCastleTarget(from, to) != to)) {
      _attemptMove(from, to);
    }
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
            for (final role in const [Role.queen, Role.rook, Role.bishop, Role.knight])
              IconButton(
                iconSize: 44,
                tooltip: role.name,
                onPressed: () => Navigator.of(ctx).pop(role),
                icon: _PieceGlyph(piece: Piece(color: side, role: role), size: 44),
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

        return SizedBox(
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
                      child: _PieceGlyph(piece: entry.$2, size: side),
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
                if (dragFrom != null && _dragAt != null)
                  Positioned(
                    left: _dragAt!.dx - side * 0.6,
                    top: _dragAt!.dy - side * 0.6,
                    width: side * 1.2,
                    height: side * 1.2,
                    child: IgnorePointer(
                      child: _PieceGlyph(
                        piece: widget.position.board.pieceAt(dragFrom)!,
                        size: side * 1.2,
                      ),
                    ),
                  ),
              ],
            ),
          ),
        );
      },
    );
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
      canvas.drawRect(rect, Paint()..color = isLight ? palette.light : palette.dark);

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
            ..shader = RadialGradient(
              colors: [palette.check, palette.check.withValues(alpha: 0)],
            ).createShader(Rect.fromCircle(center: rect.center, radius: side * 0.48)),
        );
      }

      // Coordinates on the outer edges only, in the opposite square colour.
      final labelColour = isLight ? palette.coordinateOnLight : palette.coordinateOnDark;
      if (row == 7) {
        _label(canvas, labels, sq.name[0], labelColour, side,
            Offset(rect.right - side * 0.26, rect.bottom - side * 0.28));
      }
      if (col == 0) {
        _label(canvas, labels, sq.name[1], labelColour, side,
            Offset(rect.left + side * 0.06, rect.top + side * 0.04));
      }
    }
  }

  void _label(Canvas canvas, TextPainter tp, String text, Color colour, double side, Offset at) {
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
  bool shouldRepaint(_HintPainter old) => old.dests != dests || old.side != side;
}

/// A piece drawn as an outlined Unicode glyph.
class _PieceGlyph extends StatelessWidget {
  const _PieceGlyph({required this.piece, required this.size});

  final Piece piece;
  final double size;

  @override
  Widget build(BuildContext context) {
    final glyph = _glyphs[piece.role]!;
    final isWhite = piece.color == Side.white;
    final fill = isWhite ? const Color(0xFFFBFCFA) : const Color(0xFF1B2320);
    final stroke = isWhite ? const Color(0xFF1B2320) : const Color(0xFFE9EDE7);
    final style = TextStyle(fontSize: size * 0.78, height: 1.0);

    return Center(
      child: Stack(
        alignment: Alignment.center,
        children: [
          Text(
            glyph,
            style: style.copyWith(
              foreground: Paint()
                ..style = PaintingStyle.stroke
                ..strokeWidth = size * 0.05
                ..strokeJoin = StrokeJoin.round
                ..color = stroke,
            ),
          ),
          Text(glyph, style: style.copyWith(color: fill)),
        ],
      ),
    );
  }
}
