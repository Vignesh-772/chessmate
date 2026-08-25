import 'package:flutter/material.dart';

/// Board colours, kept separate from the Material theme because the board is
/// not a Material surface — it has its own contrast requirements and must stay
/// legible in both app themes without inverting.
@immutable
class BoardPalette {
  const BoardPalette({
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

  /// Tournament vinyl: buff light squares, deep green dark squares. Chosen over
  /// the usual brown so the amber move highlights stay distinguishable from the
  /// squares themselves.
  static const tournament = BoardPalette(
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
