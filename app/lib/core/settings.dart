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
  static const _levelKey = 'default_level';
  static const _hapticsKey = 'haptics_enabled';
  static const _pieceStyleKey = 'piece_style';

  SharedPreferences? _prefs;

  String _paletteName = BoardPalette.tournament.name;
  bool _sound = true;
  bool _threatsByDefault = false;
  int _defaultLevel = 3;
  bool _haptics = true;
  String _pieceStyle = PieceStyle.clay.name;

  BoardPalette get palette => BoardPalette.byName(_paletteName);
  bool get sound => _sound;
  bool get threatsByDefault => _threatsByDefault;

  /// The rung the offline tab opens on, so somebody who has settled on a level
  /// does not have to find it again every time.
  int get defaultLevel => _defaultLevel;

  /// Separate from sound on purpose: a phone on silent in a meeting should
  /// still be able to tell you that you took a piece.
  bool get haptics => _haptics;

  PieceStyle get pieceStyle => PieceStyle.byName(_pieceStyle);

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
      _defaultLevel = (prefs.getInt(_levelKey) ?? _defaultLevel).clamp(1, 8);
      _haptics = prefs.getBool(_hapticsKey) ?? _haptics;
      _pieceStyle = prefs.getString(_pieceStyleKey) ?? _pieceStyle;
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

  Future<void> setDefaultLevel(int value) async {
    _defaultLevel = value.clamp(1, 8);
    notifyListeners();
    await _prefs?.setInt(_levelKey, _defaultLevel);
  }

  Future<void> setHaptics(bool value) async {
    _haptics = value;
    notifyListeners();
    await _prefs?.setBool(_hapticsKey, value);
  }

  Future<void> setPieceStyle(PieceStyle value) async {
    _pieceStyle = value.name;
    notifyListeners();
    await _prefs?.setString(_pieceStyleKey, value.name);
  }
}

/// Which set the pieces are drawn from.
enum PieceStyle {
  /// The moulded set: lit from the upper left, sitting on the square.
  clay('Moulded', 'Soft, three-dimensional, lit from the left'),

  /// Flat silhouettes. Faster to read at a glance, and what a lot of strong
  /// players actually prefer on a small board.
  flat('Flat', 'High-contrast silhouettes, easiest to read quickly');

  const PieceStyle(this.label, this.description);

  final String label;
  final String description;

  static PieceStyle byName(String name) =>
      PieceStyle.values.firstWhere((s) => s.name == name,
          orElse: () => PieceStyle.clay);
}
