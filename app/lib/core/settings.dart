import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'sound.dart';
import 'theme.dart';

/// Player preferences, persisted on the device.
///
/// Deliberately not part of the config layer: these belong to the person, not
/// the product, and must keep working with no network and no account.
class Settings extends ChangeNotifier {
  Settings._();

  static final Settings instance = Settings._();

  static const _paletteKey = 'board_palette';
  static const _soundKey = 'sound_enabled';
  static const _threatsKey = 'threats_by_default';

  SharedPreferences? _prefs;

  String _paletteName = BoardPalette.tournament.name;
  bool _sound = true;
  bool _threatsByDefault = false;

  BoardPalette get palette => BoardPalette.byName(_paletteName);
  bool get sound => _sound;
  bool get threatsByDefault => _threatsByDefault;

  /// Reads stored preferences.
  ///
  /// A failure here is not fatal: preferences are conveniences, and an app that
  /// refuses to start because it could not read a colour choice is worse than
  /// one that starts with the defaults.
  Future<void> load() async {
    try {
      final prefs = await SharedPreferences.getInstance();
      _prefs = prefs;
      _paletteName = prefs.getString(_paletteKey) ?? _paletteName;
      _sound = prefs.getBool(_soundKey) ?? _sound;
      _threatsByDefault = prefs.getBool(_threatsKey) ?? _threatsByDefault;
    } on Object {
      // Keep the defaults.
    }
    Sounds.instance.enabled = _sound;
    notifyListeners();
  }

  Future<void> setPalette(BoardPalette value) async {
    _paletteName = value.name;
    notifyListeners();
    await _prefs?.setString(_paletteKey, value.name);
  }

  Future<void> setSound(bool value) async {
    _sound = value;
    Sounds.instance.enabled = value;
    notifyListeners();
    await _prefs?.setBool(_soundKey, value);
  }

  Future<void> setThreatsByDefault(bool value) async {
    _threatsByDefault = value;
    notifyListeners();
    await _prefs?.setBool(_threatsKey, value);
  }
}
