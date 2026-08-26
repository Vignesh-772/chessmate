import 'package:chessmate/core/chess/moves.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('replaying an archived game', () {
    test('rebuilds positions, moves and SAN from UCI', () {
      final game = replayUci('e2e4 e7e5 g1f3'.split(' '));
      expect(game.moves.length, 3);
      expect(game.sans, ['e4', 'e5', 'Nf3']);
      expect(
        game.positions.length,
        4,
        reason: 'one position per move, plus the one at the end',
      );
    });

    test('castling survives the round trip', () {
      // The server rules engine emits castling as e1g1; dartchess represents it
      // internally as the king taking its own rook. These two have disagreed
      // before, and a mismatch would silently truncate every game in which
      // anybody castled -- which is nearly all of them.
      final game = replayUci(
        'e2e4 e7e5 g1f3 b8c6 f1c4 f8c5 e1g1'.split(' '),
      );
      expect(game.moves.length, 7);
      expect(game.sans.last, 'O-O');
    });

    test('queenside castling too', () {
      final game = replayUci(
        'd2d4 d7d5 b1c3 b8c6 c1f4 c8f5 d1d2 d8d7 e1c1'.split(' '),
      );
      expect(game.sans.last, 'O-O-O');
    });

    test('promotion carries the piece', () {
      // 1.b4 a5 2.bxa5 Nc6 3.a6 Nf6 4.axb7 Ng8 5.bxa8=Q
      final game = replayUci(
        'b2b4 a7a5 b4a5 b8c6 a5a6 g8f6 a6b7 f6g8 b7a8q'.split(' '),
      );
      expect(game.moves.length, 9);
      expect(game.sans.last, contains('=Q'));
    });

    test('a move that will not play stops the replay instead of throwing', () {
      // A truncated or corrupted row must cost the game after the bad move,
      // not the whole profile screen.
      final game = replayUci(['e2e4', 'e7e5', 'e2e4']);
      expect(game.moves.length, 2);
      expect(game.sans, ['e4', 'e5']);
    });

    test('an empty game is a starting position and nothing else', () {
      final game = replayUci(const []);
      expect(game.moves, isEmpty);
      expect(game.positions.length, 1);
    });
  });
}
