import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import 'move_quality.dart';

/// The familiar vertical bar: White's share of it is White's chance of winning.
///
/// Driven by win probability rather than raw centipawns, because a bar that
/// runs linearly in centipawns spends most of a normal game barely moving and
/// then slams to one end.
class EvalBar extends StatelessWidget {
  const EvalBar({
    super.key,
    required this.centipawns,
    required this.orientation,
    this.mateIn,
    this.width = 14,
  });

  /// From White's point of view.
  final int centipawns;
  final Side orientation;
  final int? mateIn;
  final double width;

  @override
  Widget build(BuildContext context) {
    // A forced mate is not a probability; peg the bar rather than letting the
    // logistic curve suggest the loser still has chances.
    final whiteShare = mateIn != null
        ? (centipawns >= 0 ? 1.0 : 0.0)
        : winProbability(centipawns);

    final label = switch (mateIn) {
      null => (centipawns / 100).toStringAsFixed(1),
      0 => '#',
      final m => 'M${m.abs()}',
    };

    final white = orientation == Side.white ? whiteShare : 1 - whiteShare;

    return Semantics(
      label: 'Evaluation',
      value: switch (mateIn) {
        null =>
          '${centipawns >= 0 ? 'White' : 'Black'} by '
              '${(centipawns.abs() / 100).toStringAsFixed(1)}',
        0 => 'Checkmate',
        final m => '${m > 0 ? 'White' : 'Black'} mates in ${m.abs()}',
      },
      child: Tooltip(
        message: label,
        child: SizedBox(
          width: width,
          child: ClipRRect(
            borderRadius: BorderRadius.circular(3),
            child: Column(
              children: [
                Expanded(
                  flex: (((1 - white) * 1000).round()).clamp(0, 1000),
                  child: Container(color: const Color(0xFF1B2320)),
                ),
                Expanded(
                  flex: ((white * 1000).round()).clamp(0, 1000),
                  child: Container(color: const Color(0xFFF3F5F2)),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
