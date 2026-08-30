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
  const Eval({required this.whiteProbability, this.mateIn, this.centipawns});

  /// White's chance of winning, 0..1. Derived from [winProbability] rather than
  /// from centipawns directly, because centipawns are not linear in how much an
  /// advantage matters — the same reason move quality is graded on chances.
  final double whiteProbability;

  /// Moves to mate, White-relative: positive means White delivers it. Null when
  /// the evaluation is an ordinary score.
  final int? mateIn;

  /// The raw score, White-relative. Kept beside the probability because the
  /// review screen shows a figure and a live game deliberately does not: during
  /// a game the question is "who is better", after it you want the number.
  /// Null where there was no score to read, as at the end of a decided game.
  final int? centipawns;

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
        centipawns: best.score * white,
      );
    }

    return Eval.ofScore(centipawns: best.score * white);
  }

  /// An evaluation built from a score that is already White-relative.
  ///
  /// What the review screen has: it graded every move up front and stores the
  /// centipawns, so it has no search result to hand to [from].
  /// [mateIn] of `0` means mate is already on the board, which says nothing
  /// about who delivered it — that is what the sign of the score is for.
  factory Eval.ofScore({required int centipawns, int? mateIn}) => Eval(
        whiteProbability: switch (mateIn) {
          null => winProbability(centipawns),
          0 => centipawns >= 0 ? 1.0 : 0.0,
          final mate => mate > 0 ? 1.0 : 0.0,
        },
        mateIn: mateIn,
        centipawns: centipawns,
      );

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
      other.mateIn == mateIn &&
      other.centipawns == centipawns;

  @override
  int get hashCode => Object.hash(whiteProbability, mateIn, centipawns);

  @override
  String toString() => isMate
      ? 'Eval(#$mateIn)'
      : 'Eval(${whiteProbability.toStringAsFixed(2)})';
}
