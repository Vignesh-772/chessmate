import 'package:chessmate/features/engine/engine_adapter.dart';
import 'package:chessmate/features/eval/eval.dart';
import 'package:chessmate/features/eval/eval_bar.dart';
import 'package:chessmate/features/eval/eval_controller.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// An engine that answers with whatever it is told to, when it is told to.
class _FakeEngine implements EngineAdapter {
  _FakeEngine(this.score);

  int score;
  int? mateIn;
  int searches = 0;
  int stops = 0;

  @override
  String get name => 'fake';

  @override
  Future<void> init() async {}

  @override
  Future<void> newGame() async {}

  @override
  Future<void> stop() async => stops++;

  @override
  Future<void> dispose() async {}

  @override
  Future<SearchResult> search(
    Position position, {
    SearchLimits limits = SearchLimits.quick,
    int multiPv = 1,
  }) async {
    searches++;
    final move = position.legalMoves.entries
        .expand((e) => e.value.squares.map((to) => NormalMove(from: e.key, to: to)))
        .first;
    return SearchResult(
      ranked: [ScoredMove(move: move, score: score, mateIn: mateIn)],
      depth: 1,
      nodes: 1,
      elapsed: Duration.zero,
    );
  }
}

Position _after(List<String> sans) {
  var position = Chess.initial as Position;
  for (final san in sans) {
    position = position.playUnchecked(position.parseSan(san)!);
  }
  return position;
}

void main() {
  group('an evaluation', () {
    test('is White-relative however the engine reported it', () {
      // The engine speaks from the side to move. Read straight through, the
      // bar would flip end over end every ply on an unchanged position.
      final white = _after([]);
      final black = _after(['e4']);

      final forWhite = Eval.from(
        SearchResult(
          ranked: [ScoredMove(move: NormalMove(from: Square.e2, to: Square.e4), score: 300)],
          depth: 1,
          nodes: 1,
          elapsed: Duration.zero,
        ),
        white,
      )!;
      final forBlack = Eval.from(
        SearchResult(
          ranked: [ScoredMove(move: NormalMove(from: Square.e7, to: Square.e5), score: 300)],
          depth: 1,
          nodes: 1,
          elapsed: Duration.zero,
        ),
        black,
      )!;

      expect(forWhite.whiteProbability, greaterThan(0.5),
          reason: '+300 for White to move is good for White');
      expect(forBlack.whiteProbability, lessThan(0.5),
          reason: 'the same +300 for Black to move is bad for White');
    });

    test('pegs the bar on a forced mate rather than reporting a percentage', () {
      // A mate is decided. "Very likely" is a different claim.
      final eval = Eval.from(
        SearchResult(
          ranked: [
            ScoredMove(
              move: NormalMove(from: Square.e2, to: Square.e4),
              score: 30000,
              mateIn: 3,
            ),
          ],
          depth: 1,
          nodes: 1,
          elapsed: Duration.zero,
        ),
        _after([]),
      )!;

      expect(eval.isMate, isTrue);
      expect(eval.mateIn, 3);
      expect(eval.whiteProbability, 1.0);
    });

    test('reads a finished game off the board, without an engine', () {
      // Fool's mate: Black has just mated, and White is to move.
      final mated = _after(['f3', 'e5', 'g4', 'Qh4#']);
      expect(mated.isCheckmate, isTrue);

      final eval = Eval.ofOutcome(mated)!;
      expect(eval.whiteProbability, 0.0, reason: 'White was mated');

      expect(Eval.ofOutcome(_after([])), isNull,
          reason: 'a game still in progress has no outcome to read');
    });
  });

  group('the eval controller', () {
    test('discards a result for a position no longer on screen', () async {
      // Scrubbing the timeline changes the position faster than a search
      // finishes. The bar must land on the current position, not on whichever
      // search happened to return last.
      final engine = _FakeEngine(500);
      final controller = EvalController(
        engine: engine,
        debounce: const Duration(milliseconds: 5),
      );

      controller.evaluate(_after([]));
      controller.evaluate(_after(['e4']));
      controller.evaluate(_after(['e4', 'e5']));
      await Future<void>.delayed(const Duration(milliseconds: 120));

      expect(engine.searches, 1,
          reason: 'the two superseded requests should never have been searched');
      controller.dispose();
    });

    test('answers a finished game without troubling the engine', () async {
      final engine = _FakeEngine(0);
      final controller = EvalController(
        engine: engine,
        debounce: const Duration(milliseconds: 5),
      );

      controller.evaluate(_after(['f3', 'e5', 'g4', 'Qh4#']));
      await Future<void>.delayed(const Duration(milliseconds: 60));

      expect(controller.eval?.whiteProbability, 0.0);
      expect(engine.searches, 0);
      controller.dispose();
    });
  });

  group('the eval bar', () {
    Future<void> pumpBar(
      WidgetTester tester,
      Eval? eval, {
      Side orientation = Side.white,
    }) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SizedBox(
              height: 400,
              child: EvalBar(eval: eval, orientation: orientation),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
    }

    // The bar's own colours, so the test can tell the two halves apart.
    final whiteHalf = find.byWidgetPredicate(
      (w) => w is ColoredBox && w.color == const Color(0xFFEFEFEA),
    );

    testWidgets('grows towards the side White is playing towards',
        (tester) async {
      // A bar that grows away from your own pieces reads backwards, so it has
      // to follow the board rather than the rules.
      const winning = Eval(whiteProbability: 0.9);

      await pumpBar(tester, winning);
      final boardWhiteUp = tester.getRect(whiteHalf);

      await pumpBar(tester, winning, orientation: Side.black);
      final boardBlackUp = tester.getRect(whiteHalf);

      expect(
        boardWhiteUp.bottom,
        greaterThan(boardBlackUp.bottom),
        reason: 'White fills from the bottom until the board is turned around',
      );
      expect(
        boardWhiteUp.height,
        closeTo(boardBlackUp.height, 1),
        reason: 'only the end it grows from changes, not how much of it there is',
      );
    });

    testWidgets('says who is ahead, for a screen reader', (tester) async {
      // The bar is information, not decoration, so it is not excluded from
      // semantics the way the board glyphs are.
      final handle = tester.ensureSemantics();

      await pumpBar(tester, const Eval(whiteProbability: 0.72));
      expect(find.bySemanticsLabel('White ahead, 72 percent'), findsOneWidget);

      await pumpBar(tester, const Eval(whiteProbability: 1.0, mateIn: 2));
      expect(find.bySemanticsLabel('White mates in 2 moves'), findsOneWidget);

      await pumpBar(tester, const Eval(whiteProbability: 0.5));
      expect(find.bySemanticsLabel('Evaluation level'), findsOneWidget);

      handle.dispose();
    });

    testWidgets('sits at even before the first search returns', (tester) async {
      // Jumping up from nothing would read as a claim about the position.
      final handle = tester.ensureSemantics();
      await pumpBar(tester, null);

      final half = tester.getRect(whiteHalf);
      expect(half.height, closeTo(200, 2), reason: 'half of a 400 tall bar');
      expect(find.bySemanticsLabel('Evaluation not ready'), findsOneWidget);
      handle.dispose();
    });
  });
}
