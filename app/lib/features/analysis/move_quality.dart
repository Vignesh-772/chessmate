import 'dart:math';

/// How good a move was, in the vocabulary players already know from every other
/// chess site.
enum MoveQuality {
  best('Best', '★'),
  excellent('Excellent', '!'),
  good('Good', ''),
  inaccuracy('Inaccuracy', '?!'),
  mistake('Mistake', '?'),
  blunder('Blunder', '??');

  const MoveQuality(this.label, this.glyph);

  final String label;

  /// Standard annotation symbols, so an exported PGN reads the way a chess
  /// player expects.
  final String glyph;

  bool get isBad => this == inaccuracy || this == mistake || this == blunder;
}

/// Converts a centipawn evaluation into a probability of winning, from the
/// point of view of the side the evaluation belongs to.
///
/// Classification uses this rather than raw centipawns because centipawns are
/// not linear in how much a mistake *matters*. Dropping 200 centipawns from a
/// dead-level position turns a draw into a loss; dropping the same 200 from
/// +900 changes nothing anyone will notice. Grading on raw loss calls both a
/// blunder, which is exactly the feedback that makes review screens feel wrong.
///
/// The curve is the logistic Lichess uses.
double winningChances(int centipawns) {
  final capped = centipawns.clamp(-2000, 2000);
  return 2.0 / (1.0 + exp(-0.004 * capped)) - 1.0;
}

/// Probability of winning on a 0..1 scale. This is the form an evaluation bar
/// wants; [classify] works on the -1..1 chances instead.
double winProbability(int centipawns) => (winningChances(centipawns) + 1) / 2;

/// Grades a move by how much winning probability it gave away.
///
/// [playedWasBest] short-circuits the thresholds: if the engine would have
/// played this move, it is the best move by definition, even where rounding
/// makes the loss marginally positive.
MoveQuality classify({
  required int bestScore,
  required int playedScore,
  required bool playedWasBest,
}) {
  if (playedWasBest) return MoveQuality.best;

  // On the -1..1 winning-chances scale, which is what the thresholds below are
  // calibrated against. Using the 0..1 probability instead would halve every
  // delta and grade the whole game a full category too kindly.
  final lost = winningChances(bestScore) - winningChances(playedScore);
  if (lost >= 0.30) return MoveQuality.blunder;
  if (lost >= 0.20) return MoveQuality.mistake;
  if (lost >= 0.10) return MoveQuality.inaccuracy;
  if (lost >= 0.02) return MoveQuality.good;
  return MoveQuality.excellent;
}

/// How accurate one move was, 0..100.
///
/// Graded on winning probability given away, for the same reason [classify]
/// is: centipawns are not linear in how much a mistake matters, so an accuracy
/// built on them flatters a sloppy game that stayed winning and punishes a
/// careful one played from a bad position.
///
/// The curve is an exponential falling off from 100: giving away nothing is
/// 100, a couple of percentage points barely registers, and the score drops
/// steeply through the range where a game actually turns. It is deliberately
/// generous at the top — the difference between a good move and the very best
/// one is not something a player can act on, and a metric that says otherwise
/// just makes everybody look bad.
///
/// Scores are from the mover's point of view, as [MoveAssessment] stores them.
double moveAccuracy({required int scoreBefore, required int scoreAfter}) {
  // In percentage points of winning probability, which is the scale the
  // constants below are fitted to.
  final lost =
      (winProbability(scoreBefore) - winProbability(scoreAfter)) * 100;
  // A move that improved the position is not more than accurate.
  if (lost <= 0) return 100;
  final raw = 103.1668 * exp(-0.04354 * lost) - 3.1669;
  return raw.clamp(0, 100).toDouble();
}
