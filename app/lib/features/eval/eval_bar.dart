import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import 'eval.dart';

/// The evaluation bar that runs down the side of the board.
///
/// White's share fills from whichever end White is playing towards, so the bar
/// agrees with the board rather than with the rules: flip the board and the bar
/// flips with it, because a bar that grows away from your own pieces reads
/// backwards.
///
/// During a game there is no number on it, deliberately. The bar answers "who
/// is better, and by roughly how much" at a glance, which is the question while
/// you are playing; a figure invites reading a centipawn score as a fact about
/// a position it is only an estimate of. Afterwards the question changes — you
/// are looking for how much a move cost — so the review screen turns
/// [showScore] on and gets the figure.
class EvalBar extends StatelessWidget {
  const EvalBar({
    super.key,
    required this.eval,
    this.orientation = Side.white,
    this.width = 10,
    this.showScore = false,
  });

  /// Null before the first search returns — the bar holds at even rather than
  /// jumping from nothing, which would read as a claim about the position.
  final Eval? eval;

  /// The side the board is drawn from, so the bar can agree with it.
  final Side orientation;

  final double width;

  /// Whether to put the score on the bar. Off during a game, on in review.
  final bool showScore;

  static const _light = Color(0xFFEFEFEA);
  static const _dark = Color(0xFF2B2F2C);

  double get _whiteShare => (eval?.whiteProbability ?? 0.5).clamp(0.0, 1.0);

  /// What a screen reader says. The bar is information, not decoration, so it
  /// carries a real label rather than being excluded.
  String get _label {
    final current = eval;
    if (current == null) return 'Evaluation not ready';
    if (current.mateIn case final mate?) {
      if (mate == 0) return 'Checkmate';
      final who = mate > 0 ? 'White' : 'Black';
      final moves = mate.abs();
      return '$who mates in $moves ${moves == 1 ? 'move' : 'moves'}';
    }
    // With the figure on screen, say the figure. A percentage read out beside
    // a visible "+2.5" is two ways of saying one thing, and the one the
    // sighted player is looking at is the number.
    if (showScore && current.centipawns != null) {
      final score = current.centipawns!;
      if (score == 0) return 'Evaluation level';
      final leader = score > 0 ? 'White' : 'Black';
      return '$leader ahead by ${(score.abs() / 100).toStringAsFixed(1)}';
    }
    final percent = (current.whiteProbability * 100).round();
    if (percent == 50) return 'Evaluation level';
    final leader = percent > 50 ? 'White' : 'Black';
    final share = percent > 50 ? percent : 100 - percent;
    return '$leader ahead, $share percent';
  }

  /// The figure printed on the bar, in the notation every chess screen uses.
  String? get _score {
    final current = eval;
    if (!showScore || current == null) return null;
    return switch (current.mateIn) {
      0 => '#',
      final mate? => 'M${mate.abs()}',
      null when current.centipawns != null =>
        (current.centipawns! / 100).toStringAsFixed(1),
      null => null,
    };
  }

  @override
  Widget build(BuildContext context) {
    // White fills from the bottom when the board is White's way up, and from
    // the top when it has been turned around.
    final whiteAtBottom = orientation == Side.white;
    final still = MediaQuery.maybeDisableAnimationsOf(context) ?? false;

    final bar = SizedBox(
        width: width,
        child: ClipRRect(
          borderRadius: BorderRadius.circular(width / 2),
          child: TweenAnimationBuilder<double>(
            // begin is deliberately left null: TweenAnimationBuilder then
            // animates from wherever the bar currently is, which is the whole
            // point. Setting it each build would pin the start and the bar
            // would snap instead of moving.
            tween: Tween<double>(end: _whiteShare),
            duration: still ? Duration.zero : const Duration(milliseconds: 420),
            curve: Curves.easeOutCubic,
            builder: (context, share, _) {
              final white = Expanded(
                flex: (share * 1000).round(),
                child: const ColoredBox(color: _light),
              );
              final black = Expanded(
                flex: ((1 - share) * 1000).round(),
                child: const ColoredBox(color: _dark),
              );
              return Column(
                children: whiteAtBottom ? [black, white] : [white, black],
              );
            },
          ),
        ),
      );

    final score = _score;
    return Semantics(
      label: _label,
      liveRegion: true,
      excludeSemantics: true,
      child: score == null ? bar : Tooltip(message: score, child: bar),
    );
  }
}
