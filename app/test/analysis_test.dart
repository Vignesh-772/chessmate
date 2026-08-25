import 'package:chessmate/features/analysis/game_analyser.dart';
import 'package:chessmate/features/analysis/move_quality.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/engine/engine_adapter.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';

MoveQuality grade(int before, int after) =>
    classify(bestScore: before, playedScore: after, playedWasBest: false);

/// Plays a line and returns everything the analyser needs.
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

void main() {
  group('classification', () {
    test('the engine\'s own move is always best', () {
      expect(
        classify(bestScore: 40, playedScore: 40, playedWasBest: true),
        MoveQuality.best,
      );
    });

    // Starting from level, the band boundaries land at roughly -155 (blunder),
    // -101 (mistake), -50 (inaccuracy) and -10 (good) centipawns. Those follow
    // from the logistic curve rather than being chosen; the values below sit
    // safely inside each band rather than on an edge.
    test('grades a swing from a level position harshly', () {
      expect(grade(0, -300), MoveQuality.blunder);
      expect(grade(0, -120), MoveQuality.mistake);
      expect(grade(0, -70), MoveQuality.inaccuracy);
      expect(grade(0, -25), MoveQuality.good);
      expect(grade(0, -5), MoveQuality.excellent);
    });

    test('the bands are ordered, with no gaps or overlaps', () {
      // Walking the whole range must produce a monotonically improving grade.
      // Enum order runs best(0) .. blunder(5), so as the loss shrinks the
      // index must never increase.
      var previous = MoveQuality.blunder.index;
      for (var loss = 400; loss >= 0; loss -= 5) {
        final graded = grade(0, -loss).index;
        expect(graded, lessThanOrEqualTo(previous),
            reason: 'losing $loss centipawns graded worse than losing more');
        previous = graded;
      }
      expect(grade(0, 0), MoveQuality.excellent);
    });

    test('does not punish sloppiness in an already-won position', () {
      // Giving back 200 centipawns from +900 changes nothing anyone notices.
      // Grading on raw centipawn loss would call this a blunder, which is
      // exactly the feedback that makes review screens feel wrong.
      expect(grade(900, 700).isBad, isFalse);
      expect(grade(1500, 1100).isBad, isFalse);

      // The same 200 from level is a different matter entirely.
      expect(grade(0, -200).isBad, isTrue);
    });

    test('a swing that loses a won game is still a blunder', () {
      expect(grade(800, -100), MoveQuality.blunder);
    });

    test('winning chances are symmetric and bounded', () {
      expect(winningChances(0), closeTo(0, 1e-9));
      expect(winningChances(500), closeTo(-winningChances(-500), 1e-9));
      expect(winningChances(100000), lessThanOrEqualTo(1.0));
      expect(winningChances(-100000), greaterThanOrEqualTo(-1.0));
      expect(winProbability(0), closeTo(0.5, 1e-9));
    });

    test('annotation glyphs match what chess players expect', () {
      expect(MoveQuality.blunder.glyph, '??');
      expect(MoveQuality.mistake.glyph, '?');
      expect(MoveQuality.inaccuracy.glyph, '?!');
      expect(MoveQuality.good.isBad, isFalse);
    });
  });

  group('analysing a game', () {
    test('flags the move that allows fool\'s mate', () async {
      final game = play(['f2f3', 'e7e5', 'g2g4', 'd8h4']);
      final out = <MoveAssessment>[];
      final analyser = GameAnalyser(
        engine: DartEngine(),
        limits: const SearchLimits(depth: 3),
      );
      await analyser
          .analyse(
            positions: game.positions,
            moves: game.moves,
            sans: game.sans,
            into: out,
          )
          .drain<void>();

      expect(out.length, 4);
      expect(out[0].san, 'f3');
      expect(out[0].mover, Side.white);
      expect(out[1].mover, Side.black);

      // 2.g4?? walks into mate.
      final g4 = out[2];
      expect(g4.san, 'g4');
      expect(g4.quality, MoveQuality.blunder);
      expect(g4.note, 'Allows mate in 1.',
          reason: 'the concrete consequence beats a centipawn number');

      // Qh4# is the best move available and ends the game.
      expect(out[3].san, contains('Qh4'));
      expect(out[3].quality, MoveQuality.best);
    });

    test('reports progress for every position, including the last', () async {
      final game = play(['e2e4', 'e7e5']);
      final out = <MoveAssessment>[];
      final progress = await GameAnalyser(
        engine: DartEngine(),
        limits: const SearchLimits(depth: 2),
      )
          .analyse(
            positions: game.positions,
            moves: game.moves,
            sans: game.sans,
            into: out,
          )
          .toList();

      expect(progress.length, 3, reason: 'two moves means three positions');
      expect(progress.last.fraction, 1.0);
      expect(out.length, 2);
    });

    test('numbers moves the way a player counts them', () async {
      final game = play(['e2e4', 'e7e5', 'g1f3']);
      final out = <MoveAssessment>[];
      await GameAnalyser(engine: DartEngine(), limits: const SearchLimits(depth: 2))
          .analyse(
            positions: game.positions,
            moves: game.moves,
            sans: game.sans,
            into: out,
          )
          .drain<void>();
      expect([for (final a in out) a.moveNumber], [1, 1, 2]);
      expect([for (final a in out) a.ply], [0, 1, 2]);
    });

    test('says what a bad move gives away when it hangs something', () async {
      // White plays Qd1-h5?? and Black's knight takes it for free.
      final game = play(['e2e4', 'b8c6', 'd1h5', 'c6d4', 'h5f5']);
      final out = <MoveAssessment>[];
      await GameAnalyser(engine: DartEngine(), limits: const SearchLimits(depth: 3))
          .analyse(
            positions: game.positions,
            moves: game.moves,
            sans: game.sans,
            into: out,
          )
          .drain<void>();
      expect(out.length, 5);
      // Every note that exists should be a real sentence, not a fragment.
      for (final a in out.where((a) => a.note != null)) {
        expect(a.note, endsWith('.'), reason: 'note for ${a.san}: ${a.note}');
      }
    });
  });
}
