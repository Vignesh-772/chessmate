import 'package:chessmate/features/analysis/analysis_page.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/board/chess_board.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

({List<Position> positions, List<NormalMove> moves, List<String> sans}) play(
    List<String> ucis) {
  Position current = Chess.initial;
  final positions = <Position>[current];
  final moves = <NormalMove>[];
  final sans = <String>[];
  for (final uci in ucis) {
    final move = NormalMove.fromUci(uci);
    final (next, san) = current.makeSan(move);
    moves.add(move);
    sans.add(san);
    positions.add(next);
    current = next;
  }
  return (positions: positions, moves: moves, sans: sans);
}

Widget reviewOf(List<String> ucis) {
  final game = play(ucis);
  return MaterialApp(
    home: AnalysisPage(
      positions: game.positions,
      moves: game.moves,
      sans: game.sans,
      engine: DartEngine(),
    ),
  );
}

void main() {
  testWidgets('grades a game and lets the player scrub through it',
      (tester) async {
    await tester.pumpWidget(reviewOf(['f2f3', 'e7e5', 'g2g4', 'd8h4']));
    await tester.pumpAndSettle(const Duration(seconds: 10));

    // Opens on the final position, four ply in, showing the mating move.
    expect(find.text('4 / 4'), findsOneWidget);
    expect(find.text('Best'), findsOneWidget, reason: 'Qh4# is the best move');

    // The summary counts White's blunder without the player going looking.
    expect(find.text('1 blunder'), findsOneWidget);

    // Stepping back to 2.g4 shows the verdict and the reason.
    final before = tester.widget<ChessBoard>(find.byType(ChessBoard)).position;
    await tester.tap(find.byTooltip('Previous move'));
    await tester.pumpAndSettle();
    expect(find.text('3 / 4'), findsOneWidget);
    expect(tester.widget<ChessBoard>(find.byType(ChessBoard)).position,
        isNot(before));
    expect(find.text('Blunder'), findsOneWidget);
    expect(find.text('Allows mate in 1.'), findsOneWidget,
        reason: 'the concrete consequence, not a centipawn number');

    // Jumping to the start shows the opening position and says so.
    await tester.tap(find.byTooltip('Start'));
    await tester.pumpAndSettle();
    expect(find.text('0 / 4'), findsOneWidget);
    expect(find.text('Starting position.'), findsOneWidget);
  });

  testWidgets('the review board cannot be played on', (tester) async {
    await tester.pumpWidget(reviewOf(['e2e4', 'e7e5']));
    await tester.pumpAndSettle(const Duration(seconds: 10));
    expect(tester.widget<ChessBoard>(find.byType(ChessBoard)).interactive,
        isFalse);
  });

  testWidgets('summarises each side separately', (tester) async {
    await tester.pumpWidget(reviewOf(['e2e4', 'e7e5', 'g1f3', 'b8c6']));
    await tester.pumpAndSettle(const Duration(seconds: 10));
    expect(find.text('White'), findsOneWidget);
    expect(find.text('Black'), findsOneWidget);
  });
}
