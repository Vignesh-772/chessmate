import 'package:dartchess/dartchess.dart';

/// A Fischer-increment chess clock.
///
/// **Never reads the wall clock.** Every operation takes an explicit `now`,
/// exactly as `chess-core`'s does on the server, and for the same reason: it
/// makes flag-fall deterministic and testable rather than something you can
/// only observe by waiting.
///
/// Offline only. Online clocks are the server's and are not negotiable — this
/// one is a local convenience with nothing riding on it.
class GameClock {
  GameClock({
    required this.initial,
    required this.increment,
    required DateTime startedAt,
    Side turn = Side.white,
  })  : _remaining = {Side.white: initial, Side.black: initial},
        // ignore: prefer_initializing_formals
        _turn = turn,
        _turnStartedAt = startedAt;

  /// Parses `"5+3"` into a clock. Null for anything that is not
  /// `<minutes>+<seconds>`, or for a control with no time at all.
  static GameClock? parse(String spec, {required DateTime startedAt}) {
    final parts = spec.split('+');
    if (parts.length != 2) return null;
    final minutes = int.tryParse(parts[0].trim());
    final seconds = int.tryParse(parts[1].trim());
    if (minutes == null || seconds == null) return null;
    if (minutes == 0 && seconds == 0) return null;
    return GameClock(
      initial: Duration(minutes: minutes),
      increment: Duration(seconds: seconds),
      startedAt: startedAt,
    );
  }

  final Duration initial;
  final Duration increment;

  final Map<Side, Duration> _remaining;
  Side _turn;
  DateTime _turnStartedAt;

  /// While paused the running clock stops counting. Without this, pausing an
  /// offline game would be a way to think for free — or, more likely, a way to
  /// come back to a game you have already lost on time.
  bool _paused = false;
  bool get isPaused => _paused;

  Side get turn => _turn;

  /// Time left for [side], counting down the side that is actually running.
  Duration remaining(Side side, DateTime now) {
    final base = _remaining[side]!;
    if (side != _turn || _paused) return base;
    final elapsed = now.difference(_turnStartedAt);
    final left = base - elapsed;
    return left.isNegative ? Duration.zero : left;
  }

  /// The side whose flag has fallen, if any.
  Side? flagged(DateTime now) =>
      remaining(_turn, now) == Duration.zero ? _turn : null;

  /// Records that the side to move played: deduct what they spent, add the
  /// increment, hand over.
  ///
  /// Returns false if they were already out of time, leaving the clock alone
  /// for the caller to adjudicate.
  bool onMove(DateTime now) {
    final left = remaining(_turn, now);
    if (left == Duration.zero) return false;
    _remaining[_turn] = left + increment;
    _turn = _turn.opposite;
    _turnStartedAt = now;
    return true;
  }

  void pause(DateTime now) {
    if (_paused) return;
    // Bank what the running side has spent so far, so resuming does not charge
    // them for the time the game was not being played.
    _remaining[_turn] = remaining(_turn, now);
    _paused = true;
  }

  void resume(DateTime now) {
    if (!_paused) return;
    _paused = false;
    _turnStartedAt = now;
  }

  /// Puts a side's clock back, for a takeback.
  ///
  /// Deliberately approximate: it returns the increment and hands the move
  /// back, without trying to restore the exact time spent. An offline takeback
  /// is a convenience, and reconstructing the clock precisely would mean
  /// keeping a full history of it for a feature nobody is scored on.
  void undoMove(DateTime now, {required Side to}) {
    _remaining[to] = _remaining[to]! - increment;
    if (_remaining[to]!.isNegative) _remaining[to] = Duration.zero;
    _turn = to;
    _turnStartedAt = now;
  }
}

/// `4:07`, or `12.4` under ten seconds where tenths start to matter.
String formatClock(Duration left) {
  if (left <= Duration.zero) return '0:00';
  if (left.inSeconds < 10) {
    return (left.inMilliseconds / 1000).toStringAsFixed(1);
  }
  final minutes = left.inMinutes;
  final seconds = left.inSeconds % 60;
  return '$minutes:${seconds.toString().padLeft(2, '0')}';
}
