import 'package:flutter/material.dart';

/// The eight difficulty levels, as a rank of ascending rungs.
///
/// Numbered markers are usually decoration, but strength genuinely is an
/// ordered sequence, so height carries real information here: you can see how
/// far up you are without reading anything. Replacing eight identical cards
/// with one selector is also what lets the chosen opponent have the whole
/// screen above it.
class StrengthLadder extends StatelessWidget {
  const StrengthLadder({
    super.key,
    required this.count,
    required this.selected,
    required this.onSelect,
    this.brass = const Color(0xFFC9A227),
    // Rungs below the current one are dimmed rather than full brass: the bar
    // is a strength gauge, and eight equally bright bars would read as
    // "completed" instead of "you are here".
    this.brassDim = const Color(0xFF7A6520),
    this.rung = const Color(0xFF2C4438),
    this.label = const Color(0xFF7C9083),
  });

  final int count;

  /// One-based, matching the level numbers players see.
  final int selected;
  final ValueChanged<int> onSelect;
  final Color brass;
  final Color brassDim;
  final Color rung;
  final Color label;

  @override
  Widget build(BuildContext context) {
    final reduceMotion = MediaQuery.maybeDisableAnimationsOf(context) ?? false;

    return SizedBox(
      height: 76,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.end,
        children: [
          for (var level = 1; level <= count; level++)
            Expanded(
              child: Semantics(
                button: true,
                selected: level == selected,
                label: 'Level $level',
                child: InkWell(
                  onTap: () => onSelect(level),
                  borderRadius: BorderRadius.circular(6),
                  child: Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 3),
                    child: Column(
                      mainAxisAlignment: MainAxisAlignment.end,
                      children: [
                        AnimatedContainer(
                          duration: reduceMotion
                              ? Duration.zero
                              : const Duration(milliseconds: 220),
                          curve: Curves.easeOutCubic,
                          // Height IS the information: rung 8 is twice rung 1.
                          height: 20.0 + (level / count) * 34.0,
                          decoration: BoxDecoration(
                            color: switch (level) {
                              _ when level == selected => brass,
                              _ when level < selected => brassDim,
                              _ => rung,
                            },
                            borderRadius: const BorderRadius.vertical(
                              top: Radius.circular(3),
                              bottom: Radius.circular(1),
                            ),
                          ),
                        ),
                        const SizedBox(height: 8),
                        Text(
                          '$level',
                          style: TextStyle(
                            fontSize: 12,
                            height: 1,
                            fontWeight: level == selected
                                ? FontWeight.w800
                                : FontWeight.w500,
                            color: level == selected ? brass : label,
                            fontFeatures: const [FontFeature.tabularFigures()],
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }
}
