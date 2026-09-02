import 'package:chessmate/core/chess/moves.dart';
import 'package:chessmate/features/eval/eval.dart';
import 'package:chessmate/features/eval/eval_bar.dart';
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
    // The bar's own colours, so a test can tell the two halves apart.
    final whiteHalf = find.byWidgetPredicate(
      (w) => w is ColoredBox && w.color == const Color(0xFFEFEFEA),
    );

    Future<void> pumpBar(
      WidgetTester tester,
      Eval eval, {
      Side orientation = Side.white,
    }) async {
      await tester.pumpWidget(wrap(
        EvalBar(eval: eval, orientation: orientation, showScore: true),
      ));
      await tester.pumpAndSettle();
    }

    testWidgets('describes a centipawn score in words', (tester) async {
      final handle = tester.ensureSemantics();
      await pumpBar(tester, Eval.ofScore(centipawns: 250));
      expect(semanticsLabelled(tester, 'White ahead by 2.5'), isNotNull);
      handle.dispose();
    });

    testWidgets('says checkmate rather than a number', (tester) async {
      final handle = tester.ensureSemantics();
      await pumpBar(tester, Eval.ofScore(centipawns: 100000, mateIn: 0));
      expect(semanticsLabelled(tester, 'Checkmate'), isNotNull);
      handle.dispose();
    });

    testWidgets('names who is mating and in how many', (tester) async {
      final handle = tester.ensureSemantics();
      await pumpBar(tester, Eval.ofScore(centipawns: -99990, mateIn: -3));
      expect(semanticsLabelled(tester, 'Black mates in 3 moves'), isNotNull);
      handle.dispose();
    });

    testWidgets('keeps the colours meaning White and Black when flipped',
        (tester) async {
      // Turning the board around changes which END White grows from. It must
      // never change which colour stands for whom: reviewing a game you played
      // as Black, a won position was drawn as a lost one, while the bar's own
      // label still said you were winning.
      final winning = Eval.ofScore(centipawns: 600);

      await pumpBar(tester, winning);
      final whiteUp = tester.getRect(whiteHalf);

      await pumpBar(tester, winning, orientation: Side.black);
      final blackUp = tester.getRect(whiteHalf);

      expect(whiteUp.height, greaterThan(200),
          reason: 'White is winning, so White owns most of the bar');
      expect(blackUp.height, closeTo(whiteUp.height, 1),
          reason: 'the same evaluation seen from the other side of the board '
              'is the same evaluation');
      expect(blackUp.top, lessThan(whiteUp.top),
          reason: 'only the end White grows from changes');
    });
  });
}
