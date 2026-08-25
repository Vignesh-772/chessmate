import 'package:chessmate/core/chess/moves.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/engine/engine_adapter.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';

Position pos(String fen) => Chess.fromSetup(Setup.parseFen(fen));

void main() {
  late DartEngine engine;
  setUp(() => engine = DartEngine());

  group('finds forced mates', () {
    test('mate in one', () async {
      // Ra1-a8 is mate: the g8 king is walled in by its own pawns.
      final r = await engine.search(
        pos('6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1'),
        limits: const SearchLimits(depth: 3),
      );
      expect(r.best!.move.uci, 'a1a8');
      expect(r.best!.mateIn, 1);
    });

    test('mate in two, scored by distance', () async {
      // A two-rook ladder. Four different first moves mate in two here
      // (a2a7, a2a8, b1b7, b1b8), so the distance is the assertion — pinning
      // one of them would test move ordering, not mate detection.
      final r = await engine.search(
        pos('7k/8/8/8/8/8/R7/1R5K w - - 0 1'),
        limits: const SearchLimits(depth: 4),
      );
      expect(r.best!.mateIn, 2, reason: 'mate distance must be scored by ply');
      expect(r.best!.move.uci, isIn(['a2a7', 'a2a8', 'b1b7', 'b1b8']));
    });

    test('recognises being mated rather than reporting a win', () async {
      final r = await engine.search(
        pos('6k1/5ppp/8/8/8/8/8/R5K1 b - - 0 1'),
        limits: const SearchLimits(depth: 3),
      );
      // Black is not mated yet, but every line loses to Ra8#.
      expect(r.best!.score, lessThan(0), reason: 'black is lost here');
    });
  });

  group('plays sensible chess', () {
    test('captures a hanging queen', () async {
      // Black queen on d5 is defended by nothing; white knight on c3 can take.
      final r = await engine.search(
        pos('rnb1kbnr/ppp1pppp/8/3q4/8/2N5/PPPPPPPP/R1BQKBNR w KQkq - 0 1'),
        limits: const SearchLimits(depth: 4),
      );
      expect(r.best!.move.uci, 'c3d5');
      expect(r.best!.score, greaterThan(500), reason: 'a whole queue up');
    });

    test('does not give away material for nothing', () async {
      final start = pos('rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1');
      final r = await engine.search(start, limits: const SearchLimits(depth: 4));
      // Any of the mainstream first moves is fine; a losing one is not.
      expect(r.best!.score.abs(), lessThan(200),
          reason: 'the start position is roughly balanced');
      final after = start.playUnchecked(r.best!.move);
      final reply = await engine.search(after, limits: const SearchLimits(depth: 3));
      expect(reply.best!.score, lessThan(200),
          reason: 'white\'s first move should not hand black an advantage');
    });

    test('promotes to a queen rather than underpromoting', () async {
      final r = await engine.search(
        pos('8/P6k/8/8/8/8/8/6K1 w - - 0 1'),
        limits: const SearchLimits(depth: 1),
        multiPv: 99,
      );
      final promotions = [
        for (final m in r.ranked)
          if (m.move.promotion != null) m,
      ];
      expect(promotions.first.move.uci, 'a7a8q',
          reason: 'the queen must outrank rook, bishop and knight promotions');
      expect(promotions.first.score, greaterThan(promotions.last.score + 400));
    });

    test('promotes when the pawn is about to be captured', () async {
      // The b5 knight attacks a7. Not promoting loses the pawn and the game
      // peters out to a draw; promoting wins outright.
      final r = await engine.search(
        pos('8/P5k1/8/1n6/8/8/8/6K1 w - - 0 1'),
        limits: const SearchLimits(depth: 4),
      );
      expect(r.best!.move.uci, 'a7a8q');
      // Queen (900) against Black's surviving knight (320) nets about +580.
      expect(r.best!.score, greaterThan(500), reason: 'a queen up and winning');
    });
  });

  group('search contract', () {
    test('ranks every legal move when asked for multiPv', () async {
      final p = pos('rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1');
      final r = await engine.search(p,
          limits: const SearchLimits(depth: 2), multiPv: 99);
      expect(r.ranked.length, legalMoves(p).length);
      // Ranked best-first.
      for (var i = 1; i < r.ranked.length; i++) {
        expect(r.ranked[i - 1].score, greaterThanOrEqualTo(r.ranked[i].score));
      }
    });

    test('returns nothing from a finished position', () async {
      final r = await engine.search(
        pos('R5k1/5ppp/8/8/8/8/8/6K1 b - - 0 1'),
        limits: const SearchLimits(depth: 2),
      );
      expect(r.ranked, isEmpty);
      expect(r.best, isNull);
    });

    test('respects a node ceiling', () async {
      final r = await engine.search(
        pos('rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1'),
        limits: const SearchLimits(maxNodes: 500, depth: 20),
      );
      expect(r.nodes, lessThan(1500), reason: 'the ceiling is checked per node');
      expect(r.best, isNotNull, reason: 'depth 1 always completes');
    });

    test('respects a move time and still answers', () async {
      final sw = Stopwatch()..start();
      final r = await engine.search(
        pos('r1bqkbnr/pppp1ppp/2n5/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 0 1'),
        limits: const SearchLimits(moveTime: Duration(milliseconds: 300), depth: 30),
      );
      sw.stop();
      expect(r.best, isNotNull);
      expect(sw.elapsedMilliseconds, lessThan(3000),
          reason: 'a 300ms budget must not run for seconds');
      expect(r.depth, greaterThanOrEqualTo(1));
    });

    test('deeper search is at least as good at finding the mate', () async {
      final mateIn2 = pos('7k/8/8/8/8/8/R7/1R5K w - - 0 1');
      final shallow = await engine.search(mateIn2, limits: const SearchLimits(depth: 1));
      final deep = await engine.search(mateIn2, limits: const SearchLimits(depth: 4));
      expect(shallow.best!.isMate, isFalse, reason: 'one ply cannot see a mate in two');
      expect(deep.best!.isMate, isTrue);
    });
  });
}
