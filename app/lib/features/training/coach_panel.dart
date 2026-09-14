import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../analysis/analysis_page.dart' show qualityColour;
import '../analysis/game_analyser.dart';
import 'coach.dart';

/// The coach's verdict on the last move, and — on asking — what was better.
///
/// A headline that says *which* move is being talked about — "Your last
/// move · a3?! Inaccuracy" — the cost underneath, and a button to show the
/// better move. The first version showed the grade beside a bare move name
/// and drew the better move at once, and players read it as the move to
/// play next. Every word here is past tense for that reason, the arrow on
/// the board is dashed and faded, and the better move stays hidden until it
/// is asked for: an answer you had to ask for is one you think about first.
class CoachPanel extends StatelessWidget {
  const CoachPanel({super.key, required this.coach, this.nameOf = sideName});

  final Coach coach;

  /// How to refer to the side that moved: "Your" against the computer,
  /// "White's" and "Black's" when two people share the phone.
  final String Function(Side) nameOf;

  static String sideName(Side side) =>
      side == Side.white ? "White's" : "Black's";

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return ListenableBuilder(
      listenable: coach,
      builder: (context, _) {
        final verdict = coach.verdict;
        final muted = theme.textTheme.bodyMedium?.copyWith(
          color: theme.colorScheme.onSurfaceVariant,
        );

        final List<Widget> lines;
        if (verdict != null) {
          // Nothing to ask for when the move was best: say so and stop.
          final canReveal = verdict.bestMove != null;
          final body = coach.revealed || !canReveal
              ? coach.explanation
              : coach.summary;
          lines = [
            _Headline(verdict: verdict, who: nameOf(verdict.mover)),
            if (body != null)
              Padding(
                padding: const EdgeInsets.only(top: 3),
                child: Text(body, style: muted),
              ),
            if (canReveal && !coach.revealed)
              Align(
                alignment: Alignment.centerLeft,
                child: TextButton.icon(
                  onPressed: coach.reveal,
                  style: TextButton.styleFrom(
                    visualDensity: VisualDensity.compact,
                    padding: const EdgeInsets.symmetric(horizontal: 8),
                  ),
                  icon: const Icon(Icons.visibility_outlined, size: 18),
                  label: const Text('Show best move'),
                ),
              ),
          ];
        } else if (coach.isGrading) {
          lines = [Text('Checking that last move…', style: muted)];
        } else {
          lines = [
            Text(
              'Make a move. The coach grades it afterwards; tap Show best '
              'move to see what it would have played.',
              style: muted,
            ),
          ];
        }

        return Semantics(
          container: true,
          liveRegion: true,
          label: _describe(
            verdict,
            coach.revealed ? coach.explanation : coach.summary,
            coach.isGrading,
          ),
          excludeSemantics: true,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
            child: Container(
              width: double.infinity,
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
              decoration: BoxDecoration(
                color: theme.colorScheme.primary.withValues(alpha: 0.07),
                borderRadius: BorderRadius.circular(10),
                border: Border.all(
                  color: theme.colorScheme.primary.withValues(alpha: 0.25),
                ),
              ),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Padding(
                    padding: const EdgeInsets.only(top: 1),
                    child: Icon(
                      Icons.school_outlined,
                      size: 18,
                      color: theme.colorScheme.primary,
                    ),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: lines,
                    ),
                  ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }

  /// What a screen reader says. The panel is information, not decoration.
  String _describe(MoveAssessment? verdict, String? why, bool grading) {
    if (verdict == null) {
      return grading ? 'Coach is checking that last move' : 'Coach';
    }
    final who = nameOf(verdict.mover);
    final label = verdict.quality.label.toLowerCase();
    return 'Coach: $who last move ${verdict.san} was $label. ${why ?? ''}'
        .trim();
  }
}

class _Headline extends StatelessWidget {
  const _Headline({required this.verdict, required this.who});

  final MoveAssessment verdict;
  final String who;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colour = qualityColour(verdict.quality, theme.colorScheme);
    return Text.rich(
      TextSpan(
        style: theme.textTheme.bodyMedium,
        children: [
          TextSpan(
            text: '$who last move  ',
            style: TextStyle(color: theme.colorScheme.onSurfaceVariant),
          ),
          TextSpan(
            text: '${verdict.san}${verdict.quality.glyph}',
            style: TextStyle(fontWeight: FontWeight.w800, color: colour),
          ),
          TextSpan(
            text: '  ${verdict.quality.label}',
            style: TextStyle(fontWeight: FontWeight.w600, color: colour),
          ),
        ],
      ),
    );
  }
}
