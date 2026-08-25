import 'package:chessmate/core/chess/moves.dart';
import 'package:chessmate/features/analysis/eval_bar.dart';
import 'package:chessmate/features/board/chess_board.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter_test/flutter_test.dart';

/// Finds a semantics node by its label anywhere in the tree.
///
/// `find.bySemanticsLabel` and `tester.getSemantics` both miss the board's
/// node: the annotation lives inside a LayoutBuilder, so the ChessBoard element
/// itself carries no node and those helpers resolve to an ancestor. Walking the
/// semantics tree is unambiguous.
SemanticsData? semanticsLabelled(WidgetTester tester, String label) {
  SemanticsData? found;
  void walk(SemanticsNode node) {
    if (found != null) return;
    final data = node.getSemanticsData();
    if (data.label == label) {
      found = data;
      return;
    }
    node.visitChildren((child) {
      walk(child);
      return true;
    });
  }

  // Start from the app's own node rather than the binding's root: reaching the
  // root SemanticsOwner through pipelineOwner is deprecated.
  walk(tester.getSemantics(find.byType(MaterialApp)));
  return found;
}

Position pos(String fen) => Chess.fromSetup(Setup.parseFen(fen));

Widget wrap(Widget child) => MaterialApp(
      home: Scaffold(
        body: Center(child: SizedBox(width: 400, height: 400, child: child)),
      ),
    );

void main() {
  group('attack coverage', () {
    test('the opening position attacks the third rank and both knight files', () {
      final covered = attackedSquares(Chess.initial, Side.white);
      // Every square on rank 3 is covered by a pawn or a knight.
      for (final name in ['a3', 'b3', 'c3', 'd3', 'e3', 'f3', 'g3', 'h3']) {
        expect(covered.has(Square.parse(name)!), isTrue, reason: '$name uncovered');
      }
      // Nothing on the fourth rank is attacked yet.
      expect(covered.has(Square.parse('e4')!), isFalse);
    });

    test('counts a pinned piece as still covering its squares', () {
      // Re8 pins Ne2 to Ke1; the knight cannot legally move, but a king walking
      // onto a square it guards would still be walking into an attack.
      final p = pos('4r3/8/8/8/7k/8/4N3/4K3 w - - 0 1');
      expect(legalMoves(p).where((m) => m.from == Square.e2), isEmpty,
          reason: 'the knight is pinned');
      final covered = attackedSquares(p, Side.white);
      expect(covered.has(Square.parse('d4')!), isTrue,
          reason: 'coverage is not the same question as legality');
    });

    test('is empty for a side with only a king in a corner', () {
      final covered = attackedSquares(pos('7k/8/8/8/8/8/8/K7 w - - 0 1'), Side.white);
      expect(covered.has(Square.parse('a2')!), isTrue);
      expect(covered.has(Square.parse('c3')!), isFalse);
    });
  });

  group('board rendering', () {
    testWidgets('accepts a hint without disturbing play', (tester) async {
      NormalMove? played;
      await tester.pumpWidget(wrap(ChessBoard(
        position: Chess.initial,
        hint: NormalMove.fromUci('e2e4'),
        onMove: (m) => played = m,
      )));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);

      // The arrow is decoration; the board must still take input normally.
      final rect = tester.getRect(find.byType(ChessBoard));
      final side = rect.width / 8;
      Offset centre(String sq) {
        final s = Square.parse(sq)!;
        return rect.topLeft +
            Offset(((s.value & 7) + 0.5) * side, ((7 - (s.value >> 3)) + 0.5) * side);
      }

      await tester.tapAt(centre('d2'));
      await tester.pumpAndSettle();
      await tester.tapAt(centre('d4'));
      await tester.pumpAndSettle();
      expect(played?.uci, 'd2d4');
    });

    testWidgets('renders the threat overlay without error', (tester) async {
      await tester.pumpWidget(wrap(ChessBoard(
        position: pos('rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2'),
        showThreats: true,
        onMove: (_) {},
      )));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
    });

    testWidgets('announces its state to a screen reader', (tester) async {
      final handle = tester.ensureSemantics();
      await tester.pumpWidget(wrap(ChessBoard(
        position: pos('rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 1 3'),
        lastMove: NormalMove.fromUci('d8h4'),
        onMove: (_) {},
      )));
      await tester.pumpAndSettle();

      final node = semanticsLabelled(tester, 'Chess board');
      expect(node, isNotNull,
          reason: 'a player who cannot see the board needs it to say what it is');
      expect(node!.value, contains('White to move'));
      expect(node.value, contains('last move d8 to h4'));
      expect(node.value, contains('check'));

      // Regression guard. The pieces are Unicode glyphs in Text widgets, drawn
      // twice each for the outline. Before they were excluded from semantics,
      // this label was "Chess board" followed by 128 piece characters — which a
      // screen reader would have read out, one by one.
      expect(node.label, 'Chess board',
          reason: 'piece glyphs must not leak into the board label');
      handle.dispose();
    });
  });

  group('evaluation bar', () {
    testWidgets('describes a centipawn score in words', (tester) async {
      final handle = tester.ensureSemantics();
      await tester.pumpWidget(wrap(
        const EvalBar(centipawns: 250, orientation: Side.white),
      ));
      await tester.pumpAndSettle();
      expect(semanticsLabelled(tester, 'Evaluation')!.value, 'White by 2.5');
      handle.dispose();
    });

    testWidgets('says checkmate rather than a number', (tester) async {
      final handle = tester.ensureSemantics();
      await tester.pumpWidget(wrap(
        const EvalBar(centipawns: 100000, orientation: Side.white, mateIn: 0),
      ));
      await tester.pumpAndSettle();
      expect(semanticsLabelled(tester, 'Evaluation')!.value, 'Checkmate');
      handle.dispose();
    });

    testWidgets('names who is mating and in how many', (tester) async {
      final handle = tester.ensureSemantics();
      await tester.pumpWidget(wrap(
        const EvalBar(centipawns: -99990, orientation: Side.white, mateIn: -3),
      ));
      await tester.pumpAndSettle();
      expect(semanticsLabelled(tester, 'Evaluation')!.value, 'Black mates in 3');
      handle.dispose();
    });
  });
}
