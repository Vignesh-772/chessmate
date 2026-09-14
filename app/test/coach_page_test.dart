import 'package:chessmate/core/settings.dart';
import 'package:chessmate/features/board/chess_board.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/engine/difficulty.dart';
import 'package:chessmate/features/engine/engine_adapter.dart';
import 'package:chessmate/features/play_offline/hot_seat_page.dart';
import 'package:chessmate/features/play_offline/play_computer_page.dart';
import 'package:chessmate/features/training/coach_panel.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A coach engine that always recommends e4 for White and e5 for Black, and
/// otherwise the first legal move — instantly, so the page tests are not
/// waiting on a search.
class _FixedEngine implements EngineAdapter {
  @override
  String get name => 'fixed';

  @override
  Future<void> init() async {}

  @override
  Future<void> newGame() async {}

  @override
  Future<void> stop() async {}

  @override
  Future<void> dispose() async {}

  @override
  Future<SearchResult> search(
    Position position, {
    SearchLimits limits = SearchLimits.quick,
    int multiPv = 1,
  }) async {
    final preferred = position.turn == Side.white
        ? NormalMove(from: Square.e2, to: Square.e4)
        : NormalMove(from: Square.e7, to: Square.e5);
    final move = position.isLegal(preferred)
        ? preferred
        : position.legalMoves.entries
              .expand(
                (e) => e.value.squares.map(
                  (to) => NormalMove(from: e.key, to: to),
                ),
              )
              .first;
    return SearchResult(
      ranked: [ScoredMove(move: move, score: 25)],
      depth: 1,
      nodes: 1,
      elapsed: Duration.zero,
    );
  }
}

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

Future<void> tap(WidgetTester tester, String square, Side orientation) async {
  await tester.tapAt(centreOf(tester, square, orientation));
  await tester.pumpAndSettle();
}

/// Lets the coach's debounce elapse and its (instant) search land.
///
/// `pumpAndSettle` alone stops as soon as no frame is scheduled, which is
/// before a pending timer on the fake clock has fired.
Future<void> settleCoach(WidgetTester tester) async {
  await tester.pumpAndSettle();
  await tester.pump(const Duration(milliseconds: 200));
  await tester.pumpAndSettle();
}

/// The coach's dashed "this was best" arrow — never the solid hint arrow,
/// which means "play this" and is exactly what the reveal must not look like.
NormalMove? revealOn(WidgetTester tester) =>
    tester.widget<ChessBoard>(find.byType(ChessBoard).first).reveal;

NormalMove? hintOn(WidgetTester tester) =>
    tester.widget<ChessBoard>(find.byType(ChessBoard).first).hint;

const e4 = NormalMove(from: Square.e2, to: Square.e4);
const e5 = NormalMove(from: Square.e7, to: Square.e5);

Widget computerPage({bool? coach}) => MaterialApp(
  home: PlayComputerPage(
    level: DifficultyLadder.defaults().byLevel(1),
    playerSide: Side.white,
    engine: DartEngine(),
    humanLikePacing: false,
    coach: coach,
    coachEngine: _FixedEngine(),
  ),
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    await Settings.instance.load();
  });

  group('against the computer', () {
    testWidgets('nothing is revealed before the player moves', (tester) async {
      await tester.pumpWidget(computerPage(coach: true));
      await settleCoach(tester);

      expect(find.byType(CoachPanel), findsOneWidget);
      expect(revealOn(tester), isNull, reason: 'no answer key');
      expect(hintOn(tester), isNull);
      expect(find.textContaining('Make a move'), findsOneWidget);
      expect(
        find.textContaining('Hint'),
        findsOneWidget,
        reason: 'asking is still allowed; it is a choice each time',
      );
    });

    testWidgets('after the move, the grade and the better move appear', (
      tester,
    ) async {
      await tester.pumpWidget(computerPage(coach: true));
      await settleCoach(tester);

      // Not the coach's move, so it is graded against it.
      await tap(tester, 'a2', Side.white);
      await tap(tester, 'a3', Side.white);
      await settleCoach(tester);

      expect(
        find.textContaining('Your last move'),
        findsOneWidget,
        reason: 'it must be clear which move is being graded',
      );
      expect(find.textContaining('Winning chances'), findsOneWidget);
      expect(
        find.textContaining('e4 was'),
        findsNothing,
        reason: 'the better move is withheld until asked for',
      );
      expect(revealOn(tester), isNull, reason: 'and not drawn either');

      await tester.tap(find.text('Show best move'));
      await tester.pumpAndSettle();

      expect(
        find.textContaining('e4 was'),
        findsOneWidget,
        reason: 'asked for, the explanation names what the coach wanted',
      );
      expect(
        find.text('Show best move'),
        findsNothing,
        reason: 'the button has done its job',
      );
      expect(
        revealOn(tester),
        e4,
        reason: 'and draws it, since the e-pawn is still on e2',
      );
      expect(
        hintOn(tester),
        isNull,
        reason: 'as a reveal, never as a solid "play this" arrow',
      );
      expect(
        find.text('2 ply'),
        findsOneWidget,
        reason: 'the computer still replied — the coach never blocks play',
      );
    });

    testWidgets('a best move is graded as such with nothing to reveal', (
      tester,
    ) async {
      await tester.pumpWidget(computerPage(coach: true));
      await settleCoach(tester);

      await tap(tester, 'e2', Side.white);
      await tap(tester, 'e4', Side.white);
      await settleCoach(tester);

      expect(find.textContaining('strongest move'), findsOneWidget);
      expect(
        find.text('Show best move'),
        findsNothing,
        reason: 'nothing to show when the move played was best',
      );
      expect(revealOn(tester), isNull);
    });

    testWidgets('the coach is off unless asked for, and toggles in-game', (
      tester,
    ) async {
      await tester.pumpWidget(computerPage());
      await tester.pumpAndSettle();

      expect(find.byType(CoachPanel), findsNothing);

      await tester.tap(find.byTooltip('Coach on'));
      await settleCoach(tester);
      expect(find.byType(CoachPanel), findsOneWidget);

      await tester.tap(find.byTooltip('Coach off'));
      await tester.pumpAndSettle();
      expect(find.byType(CoachPanel), findsNothing);
    });

    testWidgets('the setting decides the default', (tester) async {
      await Settings.instance.setCoachByDefault(true);
      addTearDown(() => Settings.instance.setCoachByDefault(false));

      await tester.pumpWidget(computerPage());
      await settleCoach(tester);

      expect(find.byType(CoachPanel), findsOneWidget);
    });

    testWidgets('a takeback withdraws the grade', (tester) async {
      await tester.pumpWidget(computerPage(coach: true));
      await settleCoach(tester);

      await tap(tester, 'a2', Side.white);
      await tap(tester, 'a3', Side.white);
      await settleCoach(tester);
      await tester.tap(find.text('Show best move'));
      await tester.pumpAndSettle();
      expect(find.textContaining('e4 was'), findsOneWidget);

      await tester.tap(find.text('Takeback'));
      await settleCoach(tester);

      expect(
        find.textContaining('e4 was'),
        findsNothing,
        reason: 'the graded move is no longer on the board',
      );
      expect(revealOn(tester), isNull);
    });
  });

  group('two players on one phone', () {
    testWidgets('both sides are graded', (tester) async {
      await tester.pumpWidget(
        MaterialApp(
          home: HotSeatPage(coach: true, coachEngine: _FixedEngine()),
        ),
      );
      await settleCoach(tester);
      expect(revealOn(tester), isNull);

      await tap(tester, 'e2', Side.white);
      await tap(tester, 'e4', Side.white);
      await settleCoach(tester);
      expect(find.textContaining("White's last move"), findsOneWidget);
      expect(
        find.textContaining('e4★'),
        findsOneWidget,
        reason: "White's best move was graded as such",
      );

      await tap(tester, 'a7', Side.white);
      await tap(tester, 'a6', Side.white);
      await settleCoach(tester);
      expect(
        find.textContaining("Black's last move"),
        findsOneWidget,
        reason: "Black's move was graded too",
      );
      expect(find.textContaining('e5 was'), findsNothing);
      await tester.tap(find.text('Show best move'));
      await tester.pumpAndSettle();
      expect(find.textContaining('e5 was'), findsOneWidget);
      expect(revealOn(tester), e5);
    });

    testWidgets('the coach is not there unless asked for', (tester) async {
      await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));
      await tester.pumpAndSettle();

      expect(find.byType(CoachPanel), findsNothing);
      expect(revealOn(tester), isNull);
    });
  });
}
