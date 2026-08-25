import 'package:chessmate/features/play_offline/pgn_export.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';

/// Plays a line and returns the SAN for each move, plus the final position.
(List<String>, Position) playLine(List<String> uciMoves) {
  Position pos = Chess.initial;
  final san = <String>[];
  for (final uci in uciMoves) {
    final (next, s) = pos.makeSan(NormalMove.fromUci(uci));
    pos = next;
    san.add(s);
  }
  return (san, pos);
}

void main() {
  test('exported PGN parses back to the same moves', () {
    // Fool's mate: short, and ends decisively so the result token is exercised.
    final (san, finalPos) = playLine(['f2f3', 'e7e5', 'g2g4', 'd8h4']);

    final pgn = exportPgn(
      sanMoves: san,
      result: pgnResult(finalPos),
      playedOn: DateTime(2026, 8, 26),
    );

    final reparsed = PgnGame.parsePgn(pgn);
    expect(
      reparsed.moves.mainline().map((m) => m.san).toList(),
      san,
      reason: 'a PGN we cannot read back is not a PGN',
    );
    expect(reparsed.headers['Result'], '0-1');
    expect(reparsed.headers['Date'], '2026.08.26');
  });

  test('replaying the exported PGN reaches the same position', () {
    final (san, finalPos) = playLine(
        ['e2e4', 'e7e5', 'g1f3', 'b8c6', 'f1c4', 'f8c5', 'e1g1']);

    final pgn = exportPgn(
      sanMoves: san,
      result: pgnResult(finalPos),
      playedOn: DateTime(2026, 8, 26),
    );

    Position replayed = Chess.initial;
    for (final data in PgnGame.parsePgn(pgn).moves.mainline()) {
      final move = replayed.parseSan(data.san);
      expect(move, isNotNull, reason: 'PGN contained unparseable SAN: ${data.san}');
      replayed = replayed.play(move!);
    }

    expect(replayed.fen, finalPos.fen,
        reason: 'castling is where naive PGN writers usually break');
  });

  test('an unfinished game is marked with a star', () {
    final (san, pos) = playLine(['e2e4']);
    final pgn = exportPgn(sanMoves: san, result: pgnResult(pos), playedOn: DateTime(2026, 8, 26));
    expect(pgnResult(pos), '*');
    expect(PgnGame.parsePgn(pgn).headers['Result'], '*');
  });
}
