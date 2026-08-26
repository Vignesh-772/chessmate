import 'package:dartchess/dartchess.dart';

/// Squares a king can only ever reach by castling, in dartchess's Chess960
/// representation.
///
/// dartchess reports castling as a move onto the rook's own square (`e1h1`);
/// `makeLegalMoves` adds the standard form (`e1g1`) alongside it. We keep only
/// the standard form so UCI matches the server, and because a king one square
/// from e1 can never reach a1 or h1 any other way this is lossless.
bool isRookSquareCastle(Square from, Square to) {
  if (from == Square.e1) return to == Square.a1 || to == Square.h1;
  if (from == Square.e8) return to == Square.a8 || to == Square.h8;
  return false;
}

/// Every legal move in [pos] as a playable [NormalMove].
///
/// Promotions are expanded — dartchess reports a promoting pawn as one
/// from/to pair, but UCI names the piece, so one destination is four moves.
List<NormalMove> legalMoves(Position pos) {
  final out = <NormalMove>[];
  final kingSquare = pos.board.kingOf(pos.turn);

  makeLegalMoves(pos, includeAlternateCastlingMoves: true).forEach((from, tos) {
    final role = pos.board.roleAt(from);
    for (final to in tos) {
      if (role == Role.king &&
          from == kingSquare &&
          isRookSquareCastle(from, to)) {
        continue;
      }
      if (role == Role.pawn && (to.value >= 56 || to.value < 8)) {
        for (final piece in const [
          Role.queen,
          Role.rook,
          Role.bishop,
          Role.knight,
        ]) {
          out.add(NormalMove(from: from, to: to, promotion: piece));
        }
      } else {
        out.add(NormalMove(from: from, to: to));
      }
    }
  });
  return out;
}

/// Legal moves as sorted UCI strings, matching what the server produces for the
/// same position. Used by the conformance suite.
List<String> legalMovesUci(Position pos) =>
    [for (final m in legalMoves(pos)) m.uci]..sort();

/// True when [move] removes a piece — a normal capture or en passant.
bool isCapture(Position pos, NormalMove move) {
  if (pos.board.pieceAt(move.to) != null) return true;
  // En passant: a pawn changing file onto an empty square.
  return pos.board.roleAt(move.from) == Role.pawn &&
      (move.from.value & 7) != (move.to.value & 7);
}

/// Every square [side] currently attacks in [pos].
///
/// Drives the threat overlay, which is the single most effective teaching
/// device for a beginner: "which squares are dangerous" is the question they
/// cannot yet answer by looking.
///
/// Note this is attack coverage, not legal moves — a pinned piece still attacks
/// the squares it guards, and a square defended by a pinned piece is still not
/// safe to walk onto.
SquareSet attackedSquares(Position pos, Side side) {
  var covered = SquareSet.empty;
  for (final square in pos.board.bySide(side).squares) {
    final piece = pos.board.pieceAt(square);
    if (piece == null) continue;
    covered = covered.union(attacks(piece, square, pos.board.occupied));
  }
  return covered;
}

/// Everything the review screen needs, rebuilt from a list of UCI moves.
///
/// The server archives games as UCI because that is unambiguous and compact.
/// SAN and the position at each ply are derived rather than stored: they are a
/// function of the moves, and storing a derived form is how the two get to
/// disagree.
class ReplayedGame {
  const ReplayedGame({
    required this.positions,
    required this.moves,
    required this.sans,
  });

  /// One longer than [moves]: the position before each move, plus the final one.
  final List<Position> positions;
  final List<NormalMove> moves;
  final List<String> sans;
}

/// Replays [uciMoves] from the initial position.
///
/// Stops at the first move that will not play rather than throwing. A game
/// that cannot be fully replayed is still worth showing up to the point where
/// it stopped making sense, and an exception here would take out the whole
/// profile screen over one bad row.
ReplayedGame replayUci(Iterable<String> uciMoves) {
  var position = Chess.initial as Position;
  final positions = <Position>[position];
  final moves = <NormalMove>[];
  final sans = <String>[];

  for (final uci in uciMoves) {
    final move = NormalMove.fromUci(uci);
    if (!position.isLegal(move)) break;
    final (next, san) = position.makeSan(move);
    positions.add(next);
    moves.add(move);
    sans.add(san);
    position = next;
  }
  return ReplayedGame(positions: positions, moves: moves, sans: sans);
}
