import 'dart:async';

import 'package:chessmate/features/analysis/move_quality.dart';
import 'package:chessmate/features/engine/engine_adapter.dart';
import 'package:chessmate/features/training/coach.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';

/// An engine with fixed opinions, so the coach can be tested against known
/// answers rather than against whatever a real search happens to find.
///
/// The best move for a position is looked up by FEN; anything unlisted gets
/// the first legal move at the given score. Searches can be held open so a
/// test can change the board while one is in flight.
class _ScriptedEngine implements EngineAdapter {
  int score = 0;
  final Map<String, ScoredMove> opinions = {};
  final List<Completer<void>> gates = [];
  bool hold = false;
  int searches = 0;
  int stops = 0;

  @override
  String get name => 'scripted';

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
    if (hold) {
      final gate = Completer<void>();
      gates.add(gate);
      await gate.future;
    }
    final scripted = opinions[position.fen];
    final move =
        scripted?.move ??
        position.legalMoves.entries
            .expand(
              (e) =>
                  e.value.squares.map((to) => NormalMove(from: e.key, to: to)),
            )
            .first;
    return SearchResult(
      ranked: [scripted ?? ScoredMove(move: move, score: score)],
      depth: 1,
      nodes: 1,
      elapsed: Duration.zero,
    );
  }

  void release() {
    for (final gate in gates) {
      gate.complete();
    }
    gates.clear();
  }
}

NormalMove uci(String s) => NormalMove.fromUci(s);

Position after(List<String> sans) {
  var position = Chess.initial as Position;
  for (final san in sans) {
    position = position.playUnchecked(position.parseSan(san)!);
  }
  return position;
}

/// Lets the (zero) debounce fire and the scripted search answer.
Future<void> settle() => Future<void>.delayed(const Duration(milliseconds: 20));

/// A coach with no debounce, so a test waits on nothing but the event loop.
Coach coachOf(EngineAdapter engine, Set<Side> coached) => Coach(
  engine: engine,
  coached: coached,
  limits: SearchLimits.quick,
  debounce: Duration.zero,
);

void main() {
  test('says nothing before a move, but has already looked', () async {
    // Nothing is revealed in advance — that would be an answer key. The
    // position is still searched, so the grade after the move needs one
    // search rather than two.
    final engine = _ScriptedEngine();
    final coach = coachOf(engine, {Side.white});
    addTearDown(coach.dispose);

    coach.follow(Chess.initial);
    await settle();

    expect(coach.verdict, isNull);
    expect(coach.revealFor(Chess.initial), isNull);
    expect(engine.searches, 1, reason: 'looked, quietly');
  });

  test('grades a coached move and reveals what was best', () async {
    final engine = _ScriptedEngine();
    final start = Chess.initial;
    final afterE4 = after(['e4']);
    final afterA3 = after(['a3']);
    // The engine likes e4 at +40 and thinks a3 throws most of that away.
    engine.opinions[start.fen] = ScoredMove(move: uci('e2e4'), score: 40);
    engine.opinions[afterE4.fen] = ScoredMove(move: uci('e7e5'), score: -40);
    engine.opinions[afterA3.fen] = ScoredMove(move: uci('e7e5'), score: 160);

    final coach = coachOf(engine, {Side.white});
    addTearDown(coach.dispose);
    coach.follow(start);
    await settle();

    coach.played(
      ply: 0,
      before: start,
      move: uci('a2a3'),
      san: 'a3',
      after: afterA3,
    );
    expect(coach.isGrading, isTrue);
    await settle();

    final verdict = coach.verdict;
    expect(verdict, isNotNull, reason: 'White is coached, so a3 is graded');
    expect(coach.isGrading, isFalse);
    expect(verdict!.san, 'a3');
    expect(verdict.quality, isNot(MoveQuality.best));
    expect(verdict.bestSan, 'e4', reason: 'the better move is named');
    expect(verdict.scoreBefore, 40);
    expect(
      verdict.scoreAfter,
      -160,
      reason: "the score after is the opponent's, negated into White's frame",
    );
    expect(
      coach.summary,
      isNot(contains('e4')),
      reason: 'the cost is stated at once, but the better move is not',
    );
    expect(coach.summary, contains('Winning chances fell'));
    expect(
      coach.revealFor(afterA3),
      isNull,
      reason: 'and it is not drawn until asked for',
    );
    expect(coach.revealed, isFalse);

    coach.reveal();
    expect(coach.revealed, isTrue);
    expect(
      coach.revealFor(afterA3),
      uci('e2e4'),
      reason:
          'asked for, and the e-pawn is still on e2, so the arrow makes sense',
    );
    expect(
      coach.explanation,
      contains('e4 was'),
      reason: 'the verdict comes with its explanation',
    );
    expect(
      engine.searches,
      2,
      reason: 'the position before the move was already searched',
    );

    // Playing what the engine wanted grades as best, and there is nothing
    // to reveal.
    final coach2 = coachOf(engine, {Side.white});
    addTearDown(coach2.dispose);
    coach2.follow(start);
    await settle();
    coach2.played(
      ply: 0,
      before: start,
      move: uci('e2e4'),
      san: 'e4',
      after: afterE4,
    );
    await settle();
    expect(coach2.verdict?.quality, MoveQuality.best);
    expect(coach2.verdict?.bestSan, isNull);
    expect(coach2.revealFor(afterE4), isNull);
  });

  test(
    'the reveal is withdrawn once the piece it points from has moved',
    () async {
      // An arrow from an empty square is a puzzle, not a lesson.
      final engine = _ScriptedEngine();
      final start = Chess.initial;
      final afterE3 = after(['e3']);
      engine.opinions[start.fen] = ScoredMove(move: uci('e2e4'), score: 40);

      final coach = coachOf(engine, {Side.white});
      addTearDown(coach.dispose);
      coach.follow(start);
      await settle();
      coach.played(
        ply: 0,
        before: start,
        move: uci('e2e3'),
        san: 'e3',
        after: afterE3,
      );
      await settle();

      coach.reveal();
      expect(coach.verdict?.bestSan, 'e4', reason: 'still named in the panel');
      expect(coach.revealFor(afterE3), isNull, reason: 'e2 is empty now');
    },
  );

  test('the uncoached side gets no grade', () async {
    final engine = _ScriptedEngine();
    final afterE4 = after(['e4']);
    final afterE4E5 = after(['e4', 'e5']);

    final coach = coachOf(engine, {Side.white});
    addTearDown(coach.dispose);
    coach.follow(afterE4);
    await settle();
    coach.played(
      ply: 1,
      before: afterE4,
      move: uci('e7e5'),
      san: 'e5',
      after: afterE4E5,
    );
    await settle();

    expect(coach.verdict, isNull, reason: 'Black is not coached');
  });

  test('a move made before the coach had looked is still graded', () async {
    // Somebody who moves instantly must not get a grade only sometimes; a
    // grade that depends on how fast you were is one nobody trusts.
    final engine = _ScriptedEngine();
    final start = Chess.initial;
    final afterE4 = after(['e4']);
    engine.opinions[start.fen] = ScoredMove(move: uci('e2e4'), score: 40);
    engine.opinions[afterE4.fen] = ScoredMove(move: uci('e7e5'), score: -40);

    final coach = coachOf(engine, {Side.white});
    addTearDown(coach.dispose);
    // No follow() first: the move lands on a coach that has seen nothing.
    coach.played(
      ply: 0,
      before: start,
      move: uci('e2e4'),
      san: 'e4',
      after: afterE4,
    );
    await settle();

    expect(coach.verdict?.quality, MoveQuality.best);
    expect(
      engine.searches,
      2,
      reason: 'the position before the move had to be searched too',
    );
  });

  test(
    'a reply that lands before the coach has finished does not lose the grade',
    () async {
      // At the bottom of the ladder the computer answers in a quarter of a
      // second, well inside a search. The player's move is still graded, from
      // the same two searches it would have been anyway.
      final engine = _ScriptedEngine();
      final start = Chess.initial;
      final afterA3 = after(['a3']);
      final afterA3E5 = after(['a3', 'e5']);
      engine.opinions[start.fen] = ScoredMove(move: uci('e2e4'), score: 40);
      engine.opinions[afterA3.fen] = ScoredMove(move: uci('e7e5'), score: 160);

      final coach = coachOf(engine, {Side.white});
      addTearDown(coach.dispose);
      coach.follow(start);
      await settle();

      coach.played(
        ply: 0,
        before: start,
        move: uci('a2a3'),
        san: 'a3',
        after: afterA3,
      );
      // No settle: the reply beats the search.
      coach.played(
        ply: 1,
        before: afterA3,
        move: uci('e7e5'),
        san: 'e5',
        after: afterA3E5,
      );
      await settle();

      expect(coach.verdict?.san, 'a3', reason: 'the coached move was graded');
      expect(coach.verdict?.bestSan, 'e4');
      coach.reveal();
      expect(
        coach.revealFor(afterA3E5),
        uci('e2e4'),
        reason:
            'and the reveal survives the reply, while e2 still has its pawn',
      );
      expect(
        engine.searches,
        3,
        reason: 'three positions, each searched exactly once',
      );
    },
  );

  test('a stale search never becomes a verdict', () async {
    final engine = _ScriptedEngine()..hold = true;
    final start = Chess.initial;
    final afterA3 = after(['a3']);
    engine.opinions[start.fen] = ScoredMove(move: uci('e2e4'), score: 40);

    final coach = coachOf(engine, {Side.white});
    addTearDown(coach.dispose);
    coach.follow(start);
    await settle();
    expect(coach.isThinking, isTrue);
    coach.played(
      ply: 0,
      before: start,
      move: uci('a2a3'),
      san: 'a3',
      after: afterA3,
    );
    await settle();

    // The move is taken back while the searches are still out.
    coach.follow(start);
    await settle();
    engine.release();
    await settle();

    expect(
      coach.verdict,
      isNull,
      reason: 'a3 is no longer on the board, so it must not be graded',
    );
  });

  test(
    'a takeback clears the verdict, which no longer describes the board',
    () async {
      final engine = _ScriptedEngine();
      final start = Chess.initial;
      final afterA3 = after(['a3']);
      engine.opinions[start.fen] = ScoredMove(move: uci('e2e4'), score: 40);

      final coach = coachOf(engine, {Side.white});
      addTearDown(coach.dispose);
      coach.follow(start);
      await settle();
      coach.played(
        ply: 0,
        before: start,
        move: uci('a2a3'),
        san: 'a3',
        after: afterA3,
      );
      await settle();
      expect(coach.verdict, isNotNull);

      coach.follow(start); // the move was taken back
      await settle();

      expect(coach.verdict, isNull);
      expect(coach.explanation, isNull);
      expect(coach.revealFor(start), isNull);
    },
  );

  test('a reveal is for one verdict only', () async {
    // Asking once must not turn the coach into a running commentary: the
    // next move is graded with the better move hidden again.
    final engine = _ScriptedEngine();
    final start = Chess.initial;
    final afterA3 = after(['a3']);
    final afterA3E5 = after(['a3', 'e5']);
    final afterA3E5H3 = after(['a3', 'e5', 'h3']);
    engine.opinions[start.fen] = ScoredMove(move: uci('e2e4'), score: 40);
    engine.opinions[afterA3E5.fen] = ScoredMove(move: uci('d2d4'), score: -20);

    final coach = coachOf(engine, {Side.white});
    addTearDown(coach.dispose);
    coach.follow(start);
    await settle();
    coach.played(
      ply: 0,
      before: start,
      move: uci('a2a3'),
      san: 'a3',
      after: afterA3,
    );
    await settle();
    coach.reveal();
    expect(coach.revealed, isTrue);

    coach.played(
      ply: 1,
      before: afterA3,
      move: uci('e7e5'),
      san: 'e5',
      after: afterA3E5,
    );
    await settle();
    expect(
      coach.revealed,
      isTrue,
      reason: 'an uncoached reply changes nothing',
    );

    coach.played(
      ply: 2,
      before: afterA3E5,
      move: uci('h2h3'),
      san: 'h3',
      after: afterA3E5H3,
    );
    await settle();
    expect(coach.verdict?.san, 'h3');
    expect(coach.revealed, isFalse, reason: 'a new verdict starts hidden');
    expect(coach.revealFor(afterA3E5H3), isNull);
  });

  test('never stops the engine, which may be the opponent\'s', () async {
    // At the top of the ladder the coach shares Stockfish with the opponent
    // (one per process, ADR 0007). A `stop` from the coach would abort the
    // opponent's search mid-think, and it would play whatever it had.
    final engine = _ScriptedEngine();
    final start = Chess.initial;
    final afterE4 = after(['e4']);

    final coach = coachOf(engine, {Side.white});
    coach.follow(start);
    await settle();
    coach.played(
      ply: 0,
      before: start,
      move: uci('e2e4'),
      san: 'e4',
      after: afterE4,
    );
    await settle();
    coach.follow(start);
    await settle();
    coach.dispose();
    await settle();

    expect(engine.stops, 0);
  });

  test(
    'a finished game is not searched, but the last move is still graded',
    () async {
      final engine = _ScriptedEngine();
      // Fool's mate, delivered by a coached Black.
      final before = after(['f3', 'e5', 'g4']);
      final mated = after(['f3', 'e5', 'g4', 'Qh4#']);
      engine.opinions[before.fen] = ScoredMove(
        move: uci('d8h4'),
        score: 0,
        mateIn: 1,
      );

      final coach = coachOf(engine, {Side.white, Side.black});
      addTearDown(coach.dispose);
      coach.follow(before);
      await settle();
      coach.played(
        ply: 3,
        before: before,
        move: uci('d8h4'),
        san: 'Qh4#',
        after: mated,
      );
      await settle();

      expect(coach.verdict?.quality, MoveQuality.best);
      expect(coach.verdict?.mateInForWhite, 0, reason: 'mate is on the board');
      expect(
        engine.searches,
        1,
        reason: 'a checkmated position is never sent to the engine',
      );
    },
  );
}
