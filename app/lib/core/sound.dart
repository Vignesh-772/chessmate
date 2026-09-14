import 'package:audioplayers/audioplayers.dart';

/// The board's sound effects.
enum Sfx {
  move('sounds/move.wav'),
  capture('sounds/capture.wav'),
  check('sounds/check.wav'),
  gameEnd('sounds/game_end.wav'),
  illegal('sounds/illegal.wav');

  const Sfx(this.asset);
  final String asset;
}

/// Plays short board sounds.
///
/// Every call is fire-and-forget and every failure is swallowed. Audio is
/// decoration: a device with no audio route, a platform channel that is not
/// registered (which is every widget test), or a player that is busy must never
/// turn into a move that did not happen.
class Sounds {
  Sounds({this.enabled = true});

  /// The app's shared instance. Tests can swap or disable it, but do not need
  /// to: in a widget test the platform channel is unregistered and every call
  /// fails silently by design.
  static Sounds instance = Sounds();

  bool enabled;

  /// One player per effect, reused. Creating a player per tap is what makes
  /// rapid moves stutter.
  ///
  /// Low-latency mode is the one built for effects: on Android it goes
  /// through SoundPool, which keeps the clip decoded and fires it in a few
  /// milliseconds. The default media player decodes on every play, and the
  /// hundred-odd milliseconds that costs is enough for a move sound to land
  /// after the piece has already stopped, which reads as no sound at all.
  final _players = <Sfx, AudioPlayer>{};

  Future<void> play(Sfx sfx) async {
    if (!enabled) return;
    try {
      final player = _players.putIfAbsent(
        sfx,
        () => AudioPlayer()
          ..setReleaseMode(ReleaseMode.stop)
          ..setPlayerMode(PlayerMode.lowLatency),
      );
      await player.stop();
      // The clips are normalised by the generator, so full volume is the
      // level they were designed at.
      await player.play(AssetSource(sfx.asset), volume: 1.0);
    } on Object {
      // Deliberately silent. See the class comment.
    }
  }

  Future<void> dispose() async {
    for (final player in _players.values) {
      try {
        await player.dispose();
      } on Object {
        // Nothing useful to do if a player will not release.
      }
    }
    _players.clear();
  }
}
