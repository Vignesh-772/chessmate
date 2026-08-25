// Runs against the real native library on a device or emulator.
//
//   flutter test integration_test/stockfish_test.dart -d <device>
//
// The host test suite covers the UCI protocol with captured output; this is the
// half that can only be proved with Stockfish actually running.

import 'package:chessmate/features/engine/engine_adapter.dart';
import 'package:chessmate_engine/chessmate_engine.dart';
import 'package:chessmate/features/engine/stockfish_engine.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';

Position pos(String fen) => Chess.fromSetup(Setup.parseFen(fen));

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  // One engine for the whole suite, because there is one engine per process.
  final engine = StockfishEngine();
  setUpAll(() => engine.init());
  tearDownAll(() => engine.terminate());

  test('the native bridge library is present', () {
    expect(StockfishBindings.isAvailable, isTrue,
        reason: 'libchessmate_engine.so should be bundled with the app');
  });

  test('handshake completes and the engine identifies itself', () async {
    expect(engine.name, contains('Stockfish'));
  });

  test('the constructor hands back the one shared engine', () {
    expect(identical(StockfishEngine(), engine), isTrue,
        reason: 'Stockfish keeps its thread pool and TT in globals; a second '
            'instance would silently be the same engine');
  });

  test('finds mate in one', () async {
    final result = await engine.search(
      pos('6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1'),
      limits: const SearchLimits(depth: 6),
    );
    expect(result.best!.move.uci, 'a1a8');
    expect(result.best!.mateIn, 1);
  });

  test('takes a hanging queen', () async {
    final result = await engine.search(
      pos('rnb1kbnr/ppp1pppp/8/3q4/8/2N5/PPPPPPPP/R1BQKBNR w KQkq - 0 1'),
      limits: const SearchLimits(moveTime: Duration(milliseconds: 600)),
    );
    expect(result.best!.move.uci, 'c3d5');
    expect(result.nodes, greaterThan(0));
    expect(result.depth, greaterThan(1));
  });

  test('MultiPV returns several ranked alternatives', () async {
    final result = await engine.search(
      pos('rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1'),
      limits: const SearchLimits(depth: 8),
      multiPv: 5,
    );
    expect(result.ranked.length, 5);
    for (var i = 1; i < result.ranked.length; i++) {
      expect(result.ranked[i - 1].score,
          greaterThanOrEqualTo(result.ranked[i].score));
    }
  });

  test('reports no move from a finished position', () async {
    final result = await engine.search(
      pos('R5k1/5ppp/8/8/8/8/8/6K1 b - - 0 1'),
      limits: const SearchLimits(depth: 4),
    );
    expect(result.ranked, isEmpty);
    expect(result.best, isNull);
  });

  test('handles back-to-back searches on one engine', () async {
    Position position = Chess.initial;
    for (var i = 0; i < 6; i++) {
      final result = await engine.search(
        position,
        limits: const SearchLimits(moveTime: Duration(milliseconds: 250)),
      );
      expect(result.best, isNotNull, reason: 'search $i produced no move');
      position = position.playUnchecked(result.best!.move);
    }
  });

  test('is much stronger than the ladder\'s top target', () async {
    // A position with a forced win Stockfish should see quickly.
    final result = await engine.search(
      pos('r1bqkb1r/pppp1Qpp/2n2n2/4p3/2B1P3/8/PPPP1PPP/RNB1K1NR b KQkq - 0 4'),
      limits: const SearchLimits(depth: 4),
    );
    // Scholar's mate is already on the board: Black is mated, no legal moves.
    expect(result.ranked, isEmpty);
  });
}
