import 'package:flutter/services.dart';

import 'settings.dart';

/// Vibration, behind the player's preference.
///
/// A thin wrapper rather than calling [HapticFeedback] directly, so the setting
/// is honoured everywhere by construction instead of at each of the dozen call
/// sites that would otherwise have to remember. Like sound, it fails silently:
/// a device with no vibration motor, or a platform channel that is not
/// registered in a widget test, must never turn into a move that did not
/// happen.
abstract final class Haptics {
  static Future<void> selection() => _run(HapticFeedback.selectionClick);
  static Future<void> light() => _run(HapticFeedback.lightImpact);
  static Future<void> medium() => _run(HapticFeedback.mediumImpact);
  static Future<void> heavy() => _run(HapticFeedback.heavyImpact);

  static Future<void> _run(Future<void> Function() effect) async {
    if (!Settings.instance.haptics) return;
    try {
      await effect();
    } on Object {
      // Decoration. Never worth an error.
    }
  }
}
