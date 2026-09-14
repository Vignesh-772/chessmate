import 'package:chessmate/core/settings.dart';
import 'package:chessmate/features/board/chess_board.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/engine/difficulty.dart';
import 'package:chessmate/features/play_offline/hot_seat_page.dart';
import 'package:chessmate/features/play_offline/play_computer_page.dart';
import 'package:chessmate/features/result/result_card.dart';
import 'package:chessmate/features/result/result_sheet.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A stand-in for the home screen: the first route, with a game above it.
///
/// What matters is that Home pops back *to* this route rather than pushing
/// another copy of it, so the test looks for this page's own text afterwards
/// and checks nothing else is left on the stack.
Widget launcher(Widget game) => MaterialApp(
  home: Builder(
    builder: (context) => Scaffold(
      body: Center(
        child: TextButton(
          onPressed: () =>
              Navigator.of(context)
                  .push(MaterialPageRoute<void>(builder: (_) => game)),
          child: const Text('Launch'),
        ),
      ),
    ),
  ),
);

Offset centreOf(WidgetTester tester, String square) {
  final rect = tester.getRect(find.byType(ChessBoard));
  final sq = Square.parse(square)!;
  final side = rect.width / 8;
  return rect.topLeft +
      Offset(((sq.value & 7) + 0.5) * side, (7 - (sq.value >> 3) + 0.5) * side);
}

Future<void> move(WidgetTester tester, String from, String to) async {
  await tester.tapAt(centreOf(tester, from));
  await tester.pumpAndSettle();
  await tester.tapAt(centreOf(tester, to));
  await tester.pumpAndSettle();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    await Settings.instance.load();
  });

  testWidgets(
    'a finished computer game offers Home, which returns to the start',
    (tester) async {
      await tester.pumpWidget(
        launcher(
          PlayComputerPage(
            level: DifficultyLadder.defaults().byLevel(1),
            playerSide: Side.white,
            engine: DartEngine(),
            humanLikePacing: false,
          ),
        ),
      );
      await tester.tap(find.text('Launch'));
      await tester.pumpAndSettle();

      expect(
        find.text('Home'),
        findsNothing,
        reason:
            'not while the game is on — Resign is the way out of a live game',
      );

      await move(tester, 'e2', 'e4');
      await tester.tap(find.text('Resign'));
      await tester.pumpAndSettle();
      // The result sheet arrives a beat later and has its own Home; dismiss it
      // to test the page's.
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      if (find.text('You lost').evaluate().isNotEmpty) {
        await tester.tapAt(const Offset(5, 5));
        await tester.pumpAndSettle();
      }

      expect(find.text('Home'), findsOneWidget);
      await tester.tap(find.text('Home'));
      await tester.pumpAndSettle();

      expect(
        find.text('Launch'),
        findsOneWidget,
        reason: 'back on the first route',
      );
      expect(find.byType(PlayComputerPage), findsNothing);
    },
  );

  testWidgets('the result sheet has a Home button too', (tester) async {
    var wentHome = false;
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) => Scaffold(
            body: TextButton(
              onPressed: () => ResultSheet.show(
                context,
                GameResult(
                  verdict: Verdict.lost,
                  headline: 'You lost',
                  detail: 'You resigned',
                  opponent: 'Beginner',
                  finalPosition: Chess.initial,
                  orientation: Side.white,
                  moveCount: 1,
                ),
                onHome: () => wentHome = true,
              ),
              child: const Text('Show'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('Show'));
    await tester.pumpAndSettle();

    await tester.tap(find.text('Home'));
    await tester.pumpAndSettle();

    expect(wentHome, isTrue);
    expect(
      find.text('You lost'),
      findsNothing,
      reason: 'the sheet closed first',
    );
  });

  testWidgets('a finished hot-seat game offers Home', (tester) async {
    await tester.pumpWidget(launcher(const HotSeatPage()));
    await tester.tap(find.text('Launch'));
    await tester.pumpAndSettle();
    expect(find.text('Home'), findsNothing);

    // Fool's mate.
    await move(tester, 'f2', 'f3');
    await move(tester, 'e7', 'e5');
    await move(tester, 'g2', 'g4');
    await move(tester, 'd8', 'h4');
    expect(find.textContaining('checkmate'), findsOneWidget);

    await tester.tap(find.text('Home'));
    await tester.pumpAndSettle();

    expect(find.text('Launch'), findsOneWidget);
    expect(find.byType(HotSeatPage), findsNothing);
  });
}
