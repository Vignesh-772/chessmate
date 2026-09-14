import 'package:chessmate/features/board/chess_board.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/engine/isolate_engine.dart';
import 'package:chessmate/features/engine/difficulty.dart';
import 'package:chessmate/features/play_offline/play_computer_page.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

Offset centreOf(WidgetTester tester, String square, Side orientation) {
  final rect = tester.getRect(find.byType(ChessBoard));
  final sq = Square.parse(square)!;
  final side = rect.width / 8;
  final file = sq.value & 7;
  final rank = sq.value >> 3;
  final col = orientation == Side.white ? file : 7 - file;
  final row = orientation == Side.white ? 7 - rank : rank;
  return rect.topLeft + Offset((col + 0.5) * side, (row + 0.5) * side);
}

/// The fastest rung, so tests are not waiting on a real search.
DifficultyLevel get fastLevel => DifficultyLadder.defaults().byLevel(1);

/// The page under test, wired to an in-process engine with the pacing delay
/// off. The isolate path gets its own test below.
Widget page(Side playerSide) => MaterialApp(
      home: PlayComputerPage(
        level: fastLevel,
        playerSide: playerSide,
        engine: DartEngine(),
        humanLikePacing: false,
      ),
    );

/// Pumps real time forward until [done], for work that genuinely happens off
/// the main isolate. `pumpAndSettle` cannot be used while the thinking
/// indicator is on screen — an indeterminate progress bar schedules frames
/// forever, so settling never happens.
Future<void> waitUntil(
  WidgetTester tester,
  bool Function() done, {
  Duration timeout = const Duration(seconds: 20),
}) async {
  final deadline = DateTime.now().add(timeout);
  while (!done() && DateTime.now().isBefore(deadline)) {
    // The wait must happen inside runAsync so real time passes, and the pump
    // must happen outside it — pumping within runAsync is not allowed.
    await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 30)));
    // Pump WITH a duration: the isolate runs on real time, but any Future.delayed
    // created inside the test lives on flutter_test's fake clock and only fires
    // when a pump advances it.
    await tester.pump(const Duration(milliseconds: 30));
  }
}

void main() {
  moveRailTests();
  clockTests();
  resultSheetTests();
  pauseTests();

  testWidgets('the computer replies to the player\'s move', (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();

    expect(find.text('Your move'), findsOneWidget);
    expect(find.text('0 ply'), findsOneWidget);

    await tester.tapAt(centreOf(tester, 'e2', Side.white));
    await tester.pumpAndSettle();
    await tester.tapAt(centreOf(tester, 'e4', Side.white));

    // Let the isolate search and the pacing delay elapse.
    await tester.pumpAndSettle();

    expect(find.text('2 ply'), findsOneWidget,
        reason: 'the player moved and the computer answered');
    expect(find.text('Your move'), findsOneWidget);
  });

  testWidgets('playing Black, the computer opens', (tester) async {
    await tester.pumpWidget(page(Side.black));
    await tester.pumpAndSettle();

    expect(find.text('1 ply'), findsOneWidget,
        reason: 'White is the computer here, so it must move first');
    expect(find.text('Your move'), findsOneWidget);
  });

  // Exercises the real path: a background isolate plus the pacing delay. This
  // is the only test that spawns an isolate, so it is also what proves the
  // isolate wiring works at all.
  testWidgets('the board stays locked while the computer thinks, then unlocks',
      (tester) async {
    await tester.pumpWidget(MaterialApp(
      home: PlayComputerPage(
        level: fastLevel,
        playerSide: Side.black,
        engine: IsolateEngine(),
        // The isolate is the point of this test; the pacing delay is not, and
        // mixing a fake clock with real isolate time only makes it flaky.
        humanLikePacing: false,
      ),
    ));
    await tester.pump();

    bool interactive() =>
        tester.widget<ChessBoard>(find.byType(ChessBoard).first).interactive;

    expect(interactive(), isFalse,
        reason: 'the computer is on move, so the player must not be able to drag');

    await waitUntil(tester, () => find.text('Your move').evaluate().isNotEmpty);

    expect(interactive(), isTrue);
    expect(find.text('1 ply'), findsOneWidget);
  });

  testWidgets('resign ends the game and locks the board', (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();

    await tester.tapAt(centreOf(tester, 'd2', Side.white));
    await tester.pumpAndSettle();
    await tester.tapAt(centreOf(tester, 'd4', Side.white));
    await tester.pumpAndSettle();

    await tester.tap(find.text('Resign'));
    await tester.pumpAndSettle();

    // findsWidgets, not findsOneWidget: the result sheet opens a beat after
    // the game ends and repeats the line, and whether settling reaches that
    // beat depends on how long the end-of-game buttons animate in. The sheet
    // has its own test; this one is about the page.
    expect(find.text('You resigned'), findsWidgets);
    expect(tester.widget<ChessBoard>(find.byType(ChessBoard).first).interactive, isFalse);
  });

  testWidgets('takeback returns the move to the player', (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();

    await tester.tapAt(centreOf(tester, 'e2', Side.white));
    await tester.pumpAndSettle();
    await tester.tapAt(centreOf(tester, 'e4', Side.white));
    await tester.pumpAndSettle();
    expect(find.text('2 ply'), findsOneWidget);

    await tester.tap(find.text('Takeback'));
    await tester.pumpAndSettle();

    // Both plies come back, so it is the player's turn again rather than the
    // computer's — otherwise it would simply move again.
    expect(find.text('0 ply'), findsOneWidget);
    expect(find.text('Your move'), findsOneWidget);
  });
}

/// Plays 1.e4 and lets the computer answer, so there is a history to look at.
Future<void> playOneMoveEach(WidgetTester tester) async {
  await tester.tapAt(centreOf(tester, 'e2', Side.white));
  await tester.pumpAndSettle();
  await tester.tapAt(centreOf(tester, 'e4', Side.white));
  await tester.pumpAndSettle();
}

void moveRailTests() {
  testWidgets('stepping back and forward through the moves', (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();
    await playOneMoveEach(tester);

    expect(find.text('2 ply'), findsOneWidget);

    await tester.tap(find.byTooltip('Previous move'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Looking back'), findsOneWidget);

    await tester.tap(find.text('Live'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Looking back'), findsNothing);
  });

  testWidgets('stepping forward onto the last move catches up with the game',
      (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();
    await playOneMoveEach(tester);

    await tester.tap(find.byTooltip('Previous move'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Looking back'), findsOneWidget);

    // Forward onto the present is being live, not previewing the present.
    await tester.tap(find.byTooltip('Next move'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Looking back'), findsNothing);
  });

  testWidgets('looking back does not undo anything', (tester) async {
    // The distinction that matters: this is a view, not a takeback. The game
    // must be exactly where it was when you return to it.
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();
    await playOneMoveEach(tester);

    await tester.tap(find.byTooltip('Previous move'));
    await tester.pumpAndSettle();
    expect(find.text('2 ply'), findsOneWidget,
        reason: 'the game still has both moves while being looked at');

    await tester.tap(find.text('Live'));
    await tester.pumpAndSettle();
    expect(find.text('2 ply'), findsOneWidget);
  });

  testWidgets('the timeline shows the game and marks where you are',
      (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();
    await playOneMoveEach(tester);

    // Both plies are on the strip, as their own cells.
    expect(find.text('e4'), findsOneWidget);
    expect(find.text('1'), findsOneWidget, reason: 'the move number');

    // The board is not overlapped by any of it, which is what the panel it
    // replaced got wrong.
    final board = tester.getRect(find.byType(ChessBoard));
    final strip = tester.getRect(find.text('e4'));
    expect(
      strip.top >= board.bottom || strip.bottom <= board.top,
      isTrue,
      reason: 'the moves must not sit on the board',
    );
  });

  testWidgets('tapping a move on the timeline goes straight to it',
      (tester) async {
    // The point of a strip over a stepper: eleven moves back is one tap.
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();
    await playOneMoveEach(tester);

    await tester.tap(find.text('e4'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Looking back'), findsOneWidget);

    // And tapping the last move is being live again, not previewing the
    // present.
    final sans = tester
        .widgetList<Text>(find.byType(Text))
        .map((t) => t.data)
        .whereType<String>()
        .toList();
    expect(sans, contains('e4'));

    await tester.tap(find.text('Live'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Looking back'), findsNothing);
  });

  testWidgets('the whole move list opens from under the board', (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();
    await playOneMoveEach(tester);

    await tester.tap(find.byTooltip('All moves'));
    await tester.pumpAndSettle();
    expect(find.text('Moves'), findsOneWidget, reason: 'the full list screen');
    expect(find.text('1.'), findsOneWidget);
  });
}

void pauseTests() {
  testWidgets('pausing locks the board and says so', (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();

    await tester.tap(find.byTooltip('Pause'));
    await tester.pumpAndSettle();
    expect(find.text('Paused'), findsOneWidget);

    final board = tester.widget<ChessBoard>(find.byType(ChessBoard).first);
    expect(board.interactive, isFalse,
        reason: 'a paused game must not accept moves');
  });

  testWidgets('resuming gives the board back', (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();

    await tester.tap(find.byTooltip('Pause'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Resume'));
    await tester.pumpAndSettle();

    expect(find.text('Paused'), findsNothing);
    expect(find.text('Your move'), findsOneWidget);
    final board = tester.widget<ChessBoard>(find.byType(ChessBoard).first);
    expect(board.interactive, isTrue);
  });
}

/// A clock on an offline game.
void clockTests() {
  /// A clock the test moves by hand.
  ///
  /// `pump(duration)` advances flutter_test's fake clock, not the wall clock,
  /// so a page reading DateTime.now() would never appear to tick here.
  late DateTime fakeNow;

  Widget timedPage() {
    fakeNow = DateTime(2026, 5, 1, 12);
    return MaterialApp(
      home: PlayComputerPage(
        level: fastLevel,
        playerSide: Side.white,
        engine: DartEngine(),
        humanLikePacing: false,
        timeControl: '3+2',
        now: () => fakeNow,
      ),
    );
  }

  testWidgets('an untimed game shows no clock at all', (tester) async {
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();
    expect(find.text('3:00'), findsNothing);
    expect(find.text('You'), findsNothing);
  });

  /// Every clock-shaped label on screen, in order.
  List<String> clocksOn(WidgetTester tester) => tester
      .widgetList<Text>(find.byType(Text))
      .map((t) => t.data ?? '')
      .where((text) => RegExp(r'^\d+:\d\d$').hasMatch(text))
      .toList();

  testWidgets('a timed game shows both clocks', (tester) async {
    await tester.pumpWidget(timedPage());
    await tester.pump();
    expect(find.text('You'), findsOneWidget);
    expect(clocksOn(tester), ['3:00', '3:00']);
  });

  testWidgets('pausing stops the clock', (tester) async {
    // Otherwise pausing is a way to think for free, or a way to come back to a
    // game you have already lost on time.
    await tester.pumpWidget(timedPage());
    await tester.pump();

    await tester.tap(find.byTooltip('Pause'));
    await tester.pump();
    expect(find.text('Paused'), findsOneWidget);
    final atPause = clocksOn(tester);

    // A long way past where the clock would otherwise be.
    fakeNow = fakeNow.add(const Duration(seconds: 30));
    await tester.pump(const Duration(milliseconds: 300));
    expect(clocksOn(tester), atPause,
        reason: 'neither clock may move while the game is paused');
  });

  testWidgets('the clock runs down while it is your move', (tester) async {
    await tester.pumpWidget(timedPage());
    await tester.pump();
    expect(clocksOn(tester), ['3:00', '3:00']);

    fakeNow = fakeNow.add(const Duration(seconds: 5));
    await tester.pump(const Duration(milliseconds: 300));
    expect(clocksOn(tester), ['3:00', '2:55'],
        reason: 'only the side to move is charged');
  });

  testWidgets('running out of time ends the game', (tester) async {
    await tester.pumpWidget(timedPage());
    await tester.pump();

    fakeNow = fakeNow.add(const Duration(minutes: 4));
    await tester.pump(const Duration(milliseconds: 300));

    expect(find.text('You lost on time'), findsOneWidget);
    final board = tester.widget<ChessBoard>(find.byType(ChessBoard).first);
    expect(board.interactive, isFalse);
  });
}

/// What happens the moment a game ends.
void resultSheetTests() {
  testWidgets('the result turns up a beat after the game ends, not with it',
      (tester) async {
    // Opening it in the same frame as the final move means nobody sees the
    // move that ended the game.
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();

    await tester.tapAt(centreOf(tester, 'e2', Side.white));
    await tester.pumpAndSettle();
    await tester.tapAt(centreOf(tester, 'e4', Side.white));
    await tester.pumpAndSettle();

    await tester.tap(find.text('Resign'));
    await tester.pump();
    expect(find.text('You lost'), findsNothing, reason: 'not immediately');

    await tester.pump(const Duration(milliseconds: 900));
    await tester.pumpAndSettle();
    // Twice: once on the sheet, once on the shareable card that is laid out
    // off-screen so it can be rasterised at a fixed size.
    expect(find.text('You lost'), findsNWidgets(2));
    expect(find.text('Share'), findsOneWidget);
    expect(find.text('Review'), findsOneWidget);
  });

  testWidgets('a loss is encouraging rather than commiserating',
      (tester) async {
    // Somebody who has just lost is not in the mood for a joke, and the one
    // thing they might want is another game.
    await tester.pumpWidget(page(Side.white));
    await tester.pumpAndSettle();
    await tester.tapAt(centreOf(tester, 'e2', Side.white));
    await tester.pumpAndSettle();
    await tester.tapAt(centreOf(tester, 'e4', Side.white));
    await tester.pumpAndSettle();

    await tester.tap(find.text('Resign'));
    await tester.pump(const Duration(milliseconds: 900));
    await tester.pumpAndSettle();

    expect(find.text('Play again'), findsOneWidget);
    expect(find.textContaining('next one'), findsOneWidget);
  });
}
