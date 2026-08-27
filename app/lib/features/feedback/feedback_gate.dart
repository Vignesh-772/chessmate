import 'package:shared_preferences/shared_preferences.dart';

/// Decides whether to ask somebody what they think.
///
/// Separated from the UI so the rules can be tested against a clock and a
/// counter rather than by playing forty games. Every rule here exists because
/// the alternative is the behaviour that makes people uninstall:
///
///   * **Never during a game.** Obvious, and the reason this is only ever
///     consulted from a finished-game path.
///   * **Not until they have played enough to have an opinion.** Asking after
///     one game gets you an answer about nothing.
///   * **Not straight after a loss.** The answer you get is about the loss.
///   * **Once, then a long silence.** Somebody who said no meant it.
class FeedbackGate {
  FeedbackGate._();

  static final FeedbackGate instance = FeedbackGate._();

  static const _askedKey = 'feedback_last_asked';
  static const _gaveKey = 'feedback_given';
  static const _declinedKey = 'feedback_declined_count';

  /// Enough games to have formed a view.
  static const minimumGames = 5;

  /// How long to wait after asking and being ignored.
  static const quietPeriod = Duration(days: 30);

  /// After this many declines, stop asking entirely.
  static const maxDeclines = 2;

  DateTime? _lastAsked;
  bool _given = false;
  int _declined = 0;
  bool _loaded = false;

  Future<void> load() async {
    if (_loaded) return;
    try {
      final prefs = await SharedPreferences.getInstance();
      final asked = prefs.getString(_askedKey);
      _lastAsked = asked == null ? null : DateTime.tryParse(asked);
      _given = prefs.getBool(_gaveKey) ?? false;
      _declined = prefs.getInt(_declinedKey) ?? 0;
    } on Object {
      // Defaults are the quiet ones, so a read failure cannot cause a prompt.
    }
    _loaded = true;
  }

  /// Whether to ask now.
  ///
  /// [now] is passed rather than read so this is testable without waiting a
  /// month, which is the same rule the clocks follow.
  bool shouldAsk({
    required int gamesPlayed,
    required bool justLost,
    required DateTime now,
  }) {
    if (_given) return false;
    if (_declined >= maxDeclines) return false;
    if (gamesPlayed < minimumGames) return false;
    // Asking somebody what they think of the app immediately after they lost
    // gets you an answer about the loss.
    if (justLost) return false;
    final asked = _lastAsked;
    if (asked != null && now.difference(asked) < quietPeriod) return false;
    return true;
  }

  Future<void> recordAsked(DateTime now) async {
    _lastAsked = now;
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(_askedKey, now.toIso8601String());
  }

  Future<void> recordGiven() async {
    _given = true;
    final prefs = await SharedPreferences.getInstance();
    await prefs.setBool(_gaveKey, true);
  }

  Future<void> recordDeclined() async {
    _declined += 1;
    final prefs = await SharedPreferences.getInstance();
    await prefs.setInt(_declinedKey, _declined);
  }

  void resetForTesting() {
    _lastAsked = null;
    _given = false;
    _declined = 0;
    _loaded = false;
  }
}
