import 'package:dartchess/dartchess.dart';

import '../analysis/move_quality.dart';
import '../engine/engine_adapter.dart';

/// A position's evaluation, always from White's point of view.
///
/// The engine reports from the side to move, which is the right thing for
/// choosing a move and the wrong thing for a bar: read straight through, it
/// would flip end over end every ply while the position had not changed at all.
/// Everything above this is White-relative, and the flip happens once, here.
class Eval {
  const Eval({required this.whiteProbability, this.mateIn});

  /// White's chance of winning, 0..1. Derived from [winProbability] rather than
  /// from centipawns directly, because centipawns are not linear in how much an
  /// advantage matters — the same reason move quality is graded on chances.
  final double whiteProbability;

  /// Moves to mate, White-relative: positive means White delivers it. Null when
  /// the evaluation is an ordinary score.
  final int? mateIn;

  bool get isMate => mateIn != null;

  /// The evaluation of [result] in [position], or null if there was nothing to
  /// evaluate — a finished game has no best move and therefore no opinion.
  static Eval? from(SearchResult result, Position position) {
    final best = result.best;
    if (best == null) return null;

    // One negation, at the boundary. Everything downstream is White-relative.
    final white = position.turn == Side.white ? 1 : -1;

    if (best.mateIn case final mate?) {
      final signed = mate * white;
      return Eval(
        // A forced mate is not a percentage. Peg the bar so it reads as
        // decided rather than as "very likely", which is a different claim.
        whiteProbability: signed > 0 ? 1.0 : 0.0,
        mateIn: signed,
      );
    }

    return Eval(whiteProbability: winProbability(best.score * white));
  }

  /// The evaluation of a position nobody can move in.
  ///
  /// Checkmate is the only decided result a board can show on its own; a
  /// stalemate or a dead position is a draw, and a draw is the middle.
  static Eval? ofOutcome(Position position) {
    if (!position.isGameOver) return null;
    if (position.isCheckmate) {
      // The side to move is the one mated.
      return Eval(
        whiteProbability: position.turn == Side.white ? 0.0 : 1.0,
        mateIn: 0,
      );
    }
    return const Eval(whiteProbability: 0.5);
  }

  @override
  bool operator ==(Object other) =>
      other is Eval &&
      other.whiteProbability == whiteProbability &&
      other.mateIn == mateIn;

  @override
  int get hashCode => Object.hash(whiteProbability, mateIn);

  @override
  String toString() => isMate
      ? 'Eval(#$mateIn)'
      : 'Eval(${whiteProbability.toStringAsFixed(2)})';
}
