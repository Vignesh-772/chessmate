import 'dart:math';

import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/engine/difficulty.dart';
import 'package:chessmate/features/engine/engine_adapter.dart';
import 'package:chessmate/features/engine/evaluation.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';

Position pos(String fen) => Chess.fromSetup(Setup.parseFen(fen));

/// A synthetic ranking, best first, with the given centipawn scores.
List<ScoredMove> ranking(List<int> scores) {
  const ucis = [
    'a2a3', 'b2b3', 'c2c3', 'd2d3', 'e2e3',
    'f2f3', 'g2g3', 'h2h3', 'a2a4', 'b2b4',
  ];
  return [
    for (var i = 0; i < scores.length; i++)
      ScoredMove(move: NormalMove.fromUci(ucis[i]), score: scores[i]),
  ];
}

void main() {
  final ladder = DifficultyLadder.defaults();

  group('the ladder is coherent', () {
    test('has eight rungs numbered one to eight', () {
      expect(ladder.levels.length, 8);
      expect([for (final l in ladder.levels) l.level], [1, 2, 3, 4, 5, 6, 7, 8]);
    });

    test('gets monotonically stronger', () {
      for (var i = 1; i < ladder.levels.length; i++) {
        final prev = ladder.levels[i - 1];
        final cur = ladder.levels[i];
        expect(cur.targetElo, greaterThan(prev.targetElo));
        expect(cur.blunderRate, lessThanOrEqualTo(prev.blunderRate),
            reason: 'level ${cur.level} must not blunder more than ${prev.level}');
        expect(cur.maxBlunderCentipawns, lessThanOrEqualTo(prev.maxBlunderCentipawns),
            reason: 'level ${cur.level} must not blunder worse than ${prev.level}');
        if (prev.limits.depth != null && cur.limits.depth != null) {
          expect(cur.limits.depth, greaterThanOrEqualTo(prev.limits.depth!));
        }
      }
    });

    test('the top half never blunders', () {
      for (final l in ladder.levels.where((l) => l.level >= 5)) {
        expect(l.blunders, isFalse, reason: 'level ${l.level} must play its best');
      }
    });

    test('only asks for the alternatives it can use', () {
      for (final l in ladder.levels) {
        if (!l.blunders) {
          expect(l.candidateMoves, 1,
              reason: 'level ${l.level} cannot use extra lines, and asking for '
                  'them only stops the engine pruning');
        }
      }
    });

    test('survives a round trip through config JSON', () {
      final back = DifficultyLadder.fromJson(ladder.toJson());
      expect(back.toJson(), ladder.toJson());
      expect(back.byLevel(1).blunderRate, ladder.byLevel(1).blunderRate);
      expect(back.byLevel(8).limits.moveTime, ladder.byLevel(8).limits.moveTime);
    });
  });

  group('deliberate mistakes', () {
    test('blunder rate holds up over many positions', () {
      // Five plausible moves, all within level 1's damage cap.
      final moves = ranking([0, -40, -90, -150, -220]);
      for (final level in ladder.levels.where((l) => l.blunders)) {
        final chooser = MoveChooser(level, random: Random(42));
        var offBest = 0;
        const trials = 4000;
        for (var i = 0; i < trials; i++) {
          if (chooser.choose(moves).move != moves.first.move) offBest++;
        }
        final observed = offBest / trials;
        expect(
          observed,
          closeTo(level.blunderRate, 0.03),
          reason: 'level ${level.level} aims for ${level.blunderRate}, '
              'observed ${observed.toStringAsFixed(3)}',
        );
      }
    });

    test('a mistake never costs more than the level allows', () {
      // A catastrophic option sits in the list; it must never be chosen by a
      // level whose cap excludes it.
      final moves = ranking([0, -50, -150, -320, -1200]);
      for (final level in ladder.levels) {
        final chooser = MoveChooser(level, random: Random(7));
        for (var i = 0; i < 2000; i++) {
          final loss = moves.first.score - chooser.choose(moves).score;
          expect(loss, lessThanOrEqualTo(level.maxBlunderCentipawns),
              reason: 'level ${level.level} threw away $loss centipawns');
        }
      }
    });

    test('a forced mate is never thrown away, even at level one', () {
      final mate = [
        ScoredMove(move: NormalMove.fromUci('a1a8'), score: mateScore - 1, mateIn: 1),
        ScoredMove(move: NormalMove.fromUci('b2b3'), score: 20),
        ScoredMove(move: NormalMove.fromUci('c2c3'), score: 10),
      ];
      final chooser = MoveChooser(ladder.byLevel(1), random: Random(1));
      for (var i = 0; i < 500; i++) {
        expect(chooser.choose(mate).move.uci, 'a1a8',
            reason: 'a bot that will not finish a won game is worse than a strong one');
      }
    });

    test('falls back to the best move when nothing else is close enough', () {
      // Every alternative is beyond even level 1's cap.
      final moves = ranking([0, -2000, -3000]);
      final chooser = MoveChooser(ladder.byLevel(1), random: Random(3));
      for (var i = 0; i < 200; i++) {
        expect(chooser.choose(moves).move, moves.first.move);
      }
    });

    test('refuses to choose from nothing', () {
      expect(() => MoveChooser(ladder.byLevel(1)).choose([]), throwsArgumentError);
    });
  });

  group('pacing', () {
    test('never exceeds the level\'s ceiling and never goes negative', () {
      for (final level in ladder.levels) {
        final chooser = MoveChooser(level, random: Random(11));
        for (final gap in [0, 25, 100, 400, 5000]) {
          for (final spent in [Duration.zero, const Duration(milliseconds: 800)]) {
            final t = chooser.thinkTime(ranking([0, -gap]), spent);
            expect(t, greaterThanOrEqualTo(Duration.zero));
            expect(t, lessThanOrEqualTo(level.maxThinkTime));
          }
        }
      }
    });

    test('thinks longer when the choice is close', () {
      final level = ladder.byLevel(4);
      final chooser = MoveChooser(level, random: Random(5));
      var closeTotal = 0;
      var obviousTotal = 0;
      for (var i = 0; i < 200; i++) {
        closeTotal += chooser.thinkTime(ranking([0, -5]), Duration.zero).inMilliseconds;
        obviousTotal += chooser.thinkTime(ranking([0, -900]), Duration.zero).inMilliseconds;
      }
      expect(closeTotal, greaterThan(obviousTotal),
          reason: 'a near-tie should look like it took thought');
    });

    test('time already spent searching counts toward the wait', () {
      final level = ladder.byLevel(8);
      final chooser = MoveChooser(level, random: Random(2));
      final t = chooser.thinkTime(ranking([0, -10]), const Duration(seconds: 10));
      expect(t, Duration.zero, reason: 'the engine already took longer than the budget');
    });
  });

  group('playing for real', () {
    test('a strong level takes the free queen; level one sometimes does not',
        () async {
      final hangingQueen =
          pos('rnb1kbnr/ppp1pppp/8/3q4/8/2N5/PPPPPPPP/R1BQKBNR w KQkq - 0 1');

      final strong = ComputerPlayer(
        engine: DartEngine(),
        level: ladder.byLevel(5),
        random: Random(1),
      );
      final move = await strong.chooseMove(hangingQueen, pace: false);
      expect(move!.uci, 'c3d5', reason: 'level 5 must not miss a hanging queen');

      final beginner = ComputerPlayer(
        engine: DartEngine(),
        level: ladder.byLevel(1),
        random: Random(9),
      );
      var missed = 0;
      for (var i = 0; i < 25; i++) {
        final m = await beginner.chooseMove(hangingQueen, pace: false);
        if (m!.uci != 'c3d5') missed++;
      }
      expect(missed, greaterThan(0),
          reason: 'level 1 is supposed to be beatable');
      expect(missed, lessThan(25),
          reason: 'level 1 is supposed to be weak, not blind');
    });

    test('returns null rather than a move when the game is already over',
        () async {
      final player = ComputerPlayer(engine: DartEngine(), level: ladder.byLevel(3));
      final mated = pos('R5k1/5ppp/8/8/8/8/8/6K1 b - - 0 1');
      expect(await player.chooseMove(mated, pace: false), isNull);
    });
  });
}
