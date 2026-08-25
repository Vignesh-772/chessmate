// Protocol tests against captured Stockfish output. No native library and no
// device needed — which is the point of keeping UciParser free of FFI.

import 'package:chessmate/features/engine/evaluation.dart';
import 'package:chessmate/features/engine/uci.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('info lines', () {
    test('parses a normal centipawn line', () {
      final info = UciParser.parseInfo(
        'info depth 12 seldepth 18 multipv 1 score cp 34 nodes 125000 nps 900000 '
        'hashfull 12 tbhits 0 time 138 pv e2e4 e7e5 g1f3',
      )!;
      expect(info.depth, 12);
      expect(info.multipv, 1);
      expect(info.score, 34);
      expect(info.mateIn, isNull);
      expect(info.move, 'e2e4', reason: 'the line is about the first pv move');
      expect(info.nodes, 125000);
      expect(info.timeMs, 138);
    });

    test('parses a mate score onto the shared centipawn scale', () {
      final info = UciParser.parseInfo(
          'info depth 20 multipv 1 score mate 3 nodes 5 time 1 pv a1a8')!;
      expect(info.mateIn, 3);
      expect(info.score, greaterThan(mateScore - 100),
          reason: 'MoveChooser compares raw scores, so mates must dominate');
    });

    test('a mate against us is scored as badly as one for us is scored well', () {
      final good = UciParser.parseInfo('info depth 9 score mate 2 pv a1a8')!;
      final bad = UciParser.parseInfo('info depth 9 score mate -2 pv b1b2')!;
      expect(good.score, greaterThan(0));
      expect(bad.score, lessThan(0));
      expect(good.score, -bad.score);
    });

    test('ignores progress lines that carry no move', () {
      expect(UciParser.parseInfo('info depth 1 seldepth 1 nodes 20 nps 10000'), isNull);
      expect(UciParser.parseInfo('info string NNUE evaluation using nn-x.nnue'), isNull);
      expect(UciParser.parseInfo('info currmove e2e4 currmovenumber 1'), isNull);
      expect(UciParser.parseInfo('bestmove e2e4'), isNull);
      expect(UciParser.parseInfo('Stockfish 11 64'), isNull);
    });

    test('defaults multipv to 1 when the engine omits it', () {
      expect(UciParser.parseInfo('info depth 5 score cp 10 pv d2d4')!.multipv, 1);
    });
  });

  group('bestmove lines', () {
    test('takes the move and ignores the ponder hint', () {
      expect(UciParser.parseBestMove('bestmove e2e4 ponder e7e5'), 'e2e4');
      expect(UciParser.parseBestMove('bestmove g1f3'), 'g1f3');
    });

    test('reports no move when the engine has none', () {
      expect(UciParser.parseBestMove('bestmove (none)'), isNull);
      expect(UciParser.parseBestMove('bestmove 0000'), isNull);
    });

    test('is not confused by info lines', () {
      expect(UciParser.parseBestMove('info depth 4 score cp 3 pv e2e4'), isNull);
    });
  });

  group('ranking', () {
    test('keeps the deepest line per multipv index, in index order', () {
      final infos = [
        // Depth 1 pass.
        UciParser.parseInfo('info depth 1 multipv 1 score cp 10 pv a2a3')!,
        UciParser.parseInfo('info depth 1 multipv 2 score cp 5 pv b2b3')!,
        // Depth 2 pass replaces both, and changes the engine's mind.
        UciParser.parseInfo('info depth 2 multipv 1 score cp 40 pv e2e4')!,
        UciParser.parseInfo('info depth 2 multipv 2 score cp 20 pv d2d4')!,
      ];
      final ranked = UciParser.rank(infos);
      expect(ranked.length, 2);
      expect(ranked[0].move.uci, 'e2e4');
      expect(ranked[0].score, 40);
      expect(ranked[1].move.uci, 'd2d4');
    });

    test('orders by multipv index, not by arrival', () {
      final infos = [
        UciParser.parseInfo('info depth 6 multipv 3 score cp -20 pv h2h3')!,
        UciParser.parseInfo('info depth 6 multipv 1 score cp 30 pv e2e4')!,
        UciParser.parseInfo('info depth 6 multipv 2 score cp 10 pv d2d4')!,
      ];
      expect([for (final m in UciParser.rank(infos)) m.move.uci],
          ['e2e4', 'd2d4', 'h2h3']);
    });

    test('a mate line ranks above every centipawn line', () {
      final infos = [
        UciParser.parseInfo('info depth 8 multipv 1 score mate 1 pv a1a8')!,
        UciParser.parseInfo('info depth 8 multipv 2 score cp 900 pv b1b8')!,
      ];
      final ranked = UciParser.rank(infos);
      expect(ranked.first.isMate, isTrue);
      expect(ranked.first.score, greaterThan(ranked[1].score));
    });

    test('an empty search ranks nothing', () {
      expect(UciParser.rank(const []), isEmpty);
    });
  });
}
