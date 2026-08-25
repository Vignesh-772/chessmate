import 'package:flutter/material.dart';

/// Board colours, kept separate from the Material theme because the board is
/// not a Material surface — it has its own contrast requirements and must stay
/// legible in both app themes without inverting.
@immutable
class BoardPalette {
  const BoardPalette({
    required this.name,
    required this.light,
    required this.dark,
    required this.lastMove,
    required this.selected,
    required this.check,
    required this.hint,
    required this.arrow,
    required this.threat,
    required this.coordinateOnLight,
    required this.coordinateOnDark,
  });

  /// Shown in settings.
  final String name;

  final Color light;
  final Color dark;
  final Color lastMove;
  final Color selected;
  final Color check;

  /// Legal-destination markers: a dot on an empty square, a ring on a capture.
  final Color hint;

  /// The suggested-move arrow.
  final Color arrow;

  /// Squares the opponent attacks, under the threat overlay.
  final Color threat;
  final Color coordinateOnLight;
  final Color coordinateOnDark;

  /// Every palette, in the order the settings screen offers them.
  static const all = [tournament, slate, highContrast];

  static BoardPalette byName(String name) =>
      all.firstWhere((p) => p.name == name, orElse: () => tournament);

  /// Tournament vinyl: buff light squares, deep green dark squares. Chosen over
  /// the usual brown so the amber move highlights stay distinguishable from the
  /// squares themselves.
  static const tournament = BoardPalette(
    name: 'Tournament',
    light: Color(0xFFE9EDE7),
    dark: Color(0xFF5D8269),
    lastMove: Color(0x66F2C14E),
    selected: Color(0x99F2C14E),
    check: Color(0xCCD64545),
    hint: Color(0x4D1B2A22),
    arrow: Color(0xCC1F6E52),
    threat: Color(0x33C0392B),
    coordinateOnLight: Color(0xFF5D8269),
    coordinateOnDark: Color(0xFFE9EDE7),
  );

  /// Blue and orange throughout, because that pair stays distinguishable under
  /// every common form of colour vision deficiency. The tournament palette
  /// leans on green squares against amber and red highlights, which is exactly
  /// the combination deuteranopia and protanopia collapse.
  static const slate = BoardPalette(
    name: 'Slate (colour-blind safe)',
    light: Color(0xFFE4E7EC),
    dark: Color(0xFF6B7C93),
    lastMove: Color(0x66E08A2E),
    selected: Color(0x99E08A2E),
    check: Color(0xCCB65C00),
    hint: Color(0x4D1C2733),
    arrow: Color(0xCC0B6BA8),
    threat: Color(0x33B65C00),
    coordinateOnLight: Color(0xFF6B7C93),
    coordinateOnDark: Color(0xFFE4E7EC),
  );

  /// Maximum separation between the two square colours, for low vision. Kept
  /// distinct from Slate: high contrast and colour-blind safety are different
  /// needs, and a palette that tries to serve both serves neither well.
  static const highContrast = BoardPalette(
    name: 'High contrast',
    light: Color(0xFFFFFFFF),
    dark: Color(0xFF2A2A2A),
    lastMove: Color(0x99FFC400),
    selected: Color(0xCCFFC400),
    check: Color(0xE6FF3B30),
    hint: Color(0x66007AFF),
    arrow: Color(0xE6007AFF),
    threat: Color(0x40FF3B30),
    coordinateOnLight: Color(0xFF2A2A2A),
    coordinateOnDark: Color(0xFFFFFFFF),
  );
}

const _seed = Color(0xFF1F6E52);

ThemeData chessmateTheme(Brightness brightness) {
  final scheme = ColorScheme.fromSeed(seedColor: _seed, brightness: brightness);
  return ThemeData(
    colorScheme: scheme,
    useMaterial3: true,
    scaffoldBackgroundColor: scheme.surface,
    appBarTheme: AppBarTheme(
      backgroundColor: scheme.surface,
      surfaceTintColor: Colors.transparent,
      centerTitle: false,
    ),
  );
}
