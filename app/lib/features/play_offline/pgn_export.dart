import 'package:dartchess/dartchess.dart';

/// Builds a PGN from a finished or in-progress game's SAN moves.
///
/// Built through dartchess's own PGN model rather than string concatenation, so
/// the movetext numbering, line wrapping and result token are produced by the
/// same code that parses PGN. `pgn_export_test.dart` proves the output parses
/// back to the same moves.
String exportPgn({
  required List<String> sanMoves,
  required String result,
  required DateTime playedOn,
  String event = 'Hot seat',
  String white = 'Player 1',
  String black = 'Player 2',
}) {
  final root = PgnNode<PgnNodeData>();
  PgnNode<PgnNodeData> node = root;
  for (final san in sanMoves) {
    final child = PgnChildNode(PgnNodeData(san: san));
    node.children.add(child);
    node = child;
  }

  final game = PgnGame<PgnNodeData>(
    headers: {
      'Event': event,
      'Site': 'ChessMate',
      // PGN dates are YYYY.MM.DD with zero padding, not ISO-8601.
      'Date':
          '${playedOn.year.toString().padLeft(4, '0')}.'
          '${playedOn.month.toString().padLeft(2, '0')}.'
          '${playedOn.day.toString().padLeft(2, '0')}',
      'Round': '-',
      'White': white,
      'Black': black,
      'Result': result,
    },
    moves: root,
    comments: const [],
  );

  return game.makePgn();
}

/// The PGN result token for a position, or `*` while the game is unfinished.
String pgnResult(Position position) {
  if (position.isCheckmate) {
    return position.turn == Side.white ? '0-1' : '1-0';
  }
  if (position.isStalemate || position.isInsufficientMaterial) return '1/2-1/2';
  return '*';
}
