import 'package:chessmate/features/analysis/analysis_page.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/board/chess_board.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:chessmate/features/puzzles/puzzle.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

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
  TestWidgetsFlutterBinding.ensureInitialized();
  mistakeCaptureTests();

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

/// Reviewing a game has to fill the practice set on its own.
void mistakeCaptureTests() {
  group('the mistakes a game leaves behind', () {
    setUp(() async {
      SharedPreferences.setMockInitialValues({});
      await PuzzleStore.instance.clearSaved();
    });

    testWidgets('are filed without anybody asking', (tester) async {
      // "Your mistakes" was permanently greyed out: the only way to fill it was
      // to open review, scrub to a bad move and tap Practise. The set is meant
      // to be the one place with no content pipeline — every puzzle a position
      // the player has already got wrong — and that only works if finishing a
      // game fills it.
      final game = play(['f2f3', 'e7e5', 'g2g4', 'd8h4']);
      await tester.pumpWidget(MaterialApp(
        home: AnalysisPage(
          positions: game.positions,
          moves: game.moves,
          sans: game.sans,
          // White played the two losing moves, so White is the one being
          // reviewed.
          orientation: Side.white,
          engine: DartEngine(),
        ),
      ));
      await tester.pumpAndSettle(const Duration(seconds: 20));

      expect(PuzzleStore.instance.saved, isNotEmpty,
          reason: 'a game thrown away in four moves leaves something to learn');
      expect(PuzzleStore.instance.saved.length, lessThanOrEqualTo(3),
          reason: 'a bad game should leave a few things to work on, not thirty');
      expect(find.textContaining('Your mistakes'), findsOneWidget,
          reason: 'a set that fills silently is one nobody knows to open');
    });

    testWidgets('are only ever the reviewed player\'s own moves',
        (tester) async {
      // Practising your opponent's blunder teaches you nothing about your game.
      final game = play(['f2f3', 'e7e5', 'g2g4', 'd8h4']);
      await tester.pumpWidget(MaterialApp(
        home: AnalysisPage(
          positions: game.positions,
          moves: game.moves,
          sans: game.sans,
          orientation: Side.black,
          engine: DartEngine(),
        ),
      ));
      await tester.pumpAndSettle(const Duration(seconds: 20));

      // Black's moves in this game are e5 and the mating Qh4 — neither is a
      // mistake, so there is nothing of Black's to keep.
      expect(PuzzleStore.instance.saved, isEmpty);
    });
  });
}
