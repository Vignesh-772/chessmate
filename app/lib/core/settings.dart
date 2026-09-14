import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'sound.dart';
import 'theme.dart';
import '../features/pieces/piece_set.dart';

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
  static const _evalBarKey = 'eval_bar_enabled';
  static const _coachKey = 'coach_by_default';

  SharedPreferences? _prefs;

  String _paletteName = BoardPalette.tournament.name;
  bool _sound = true;
  bool _threatsByDefault = false;
  int _defaultLevel = 3;
  bool _haptics = true;
  String _pieceSetId = PieceSets.fallback.id;
  bool _evalBar = true;
  bool _coachByDefault = false;

  BoardPalette get palette => BoardPalette.byName(_paletteName);
  bool get sound => _sound;
  bool get threatsByDefault => _threatsByDefault;

  /// The rung the offline tab opens on, so somebody who has settled on a level
  /// does not have to find it again every time.
  int get defaultLevel => _defaultLevel;

  /// Separate from sound on purpose: a phone on silent in a meeting should
  /// still be able to tell you that you took a piece.
  bool get haptics => _haptics;

  /// Whether the evaluation bar is drawn beside the board.
  ///
  /// On by default, and this switch only turns it off for the person who
  /// touched it. Whether it exists at all in online games is a server flag —
  /// see `eval_bar_enabled` — because half the players having it and half not
  /// is the one arrangement that would be unfair.
  bool get evalBar => _evalBar;

  /// Whether offline games open with the coach on.
  ///
  /// Off by default: a grade on every move is a lesson when you asked for
  /// one and a heckle when you did not. It can still be switched on or off
  /// during any game.
  bool get coachByDefault => _coachByDefault;

  /// Which set the pieces are drawn from.
  ///
  /// Stored as an id rather than an enum so a set added later — including one
  /// the player chooses or downloads — needs no migration here.
  PieceSet get pieceSet => PieceSets.byId(_pieceSetId);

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
      _pieceSetId = prefs.getString(_pieceStyleKey) ?? _pieceSetId;
      _evalBar = prefs.getBool(_evalBarKey) ?? _evalBar;
      _coachByDefault = prefs.getBool(_coachKey) ?? _coachByDefault;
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

  Future<void> setEvalBar(bool value) async {
    _evalBar = value;
    notifyListeners();
    await _prefs?.setBool(_evalBarKey, value);
  }

  Future<void> setCoachByDefault(bool value) async {
    _coachByDefault = value;
    notifyListeners();
    await _prefs?.setBool(_coachKey, value);
  }

  Future<void> setPieceSet(PieceSet value) async {
    _pieceSetId = value.id;
    notifyListeners();
    await _prefs?.setString(_pieceStyleKey, value.id);
  }
}
