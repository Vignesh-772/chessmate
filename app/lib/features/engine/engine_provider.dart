import 'difficulty.dart';
import 'engine_adapter.dart';
import 'isolate_engine.dart';

import 'package:chessmate_engine/chessmate_engine.dart';

import 'stockfish_engine.dart';

/// Picks the engine for a difficulty level.
///
/// The top two rungs ask for more strength than the Dart search can reach, so
/// they use Stockfish where it is available. Everything below stays on the Dart
/// engine, because that is what the ladder was calibrated against — Stockfish
/// at depth 1 is a great deal stronger than our search at depth 1, and swapping
/// it in underneath level 1 would quietly make "Beginner" beat beginners.
///
/// Recalibrating the whole ladder onto Stockfish's own `UCI_LimitStrength` and
/// `UCI_Elo` (both of which Stockfish 11 supports) is the natural follow-up; it
/// needs the levels re-measured, not just re-pointed.
class EngineProvider {
  const EngineProvider._();

  /// Levels at or above this use the native engine when it is present.
  static const nativeFromLevel = 7;

  static EngineAdapter forLevel(DifficultyLevel level) {
    if (level.level >= nativeFromLevel && StockfishBindings.isAvailable) {
      return StockfishEngine();
    }
    return IsolateEngine();
  }

  /// What the player is actually facing, for the about screen and bug reports.
  static String describe(DifficultyLevel level) => forLevel(level).name;

  /// The coach's engine, and how hard it should look.
  ///
  /// Stockfish wherever it exists, at whatever level. A coach only earns
  /// trust by being stronger than the opponent, and the Dart search is not:
  /// in the time a live game can spare it reaches depth 4, which is level 3.
  /// Following it exactly against anything above that loses, and calling
  /// that "coaching" is worse than no coach.
  ///
  /// At the top of the ladder the opponent is Stockfish too, and there is
  /// one per process (ADR 0007). That is fine: it runs searches one at a
  /// time, the coach never sends `stop`, and its searches simply queue
  /// behind the opponent's. The grade arrives a beat later there, and
  /// nothing about the opponent's play changes.
  static (EngineAdapter, SearchLimits) forCoach() {
    if (StockfishBindings.isAvailable) {
      return (
        StockfishEngine(),
        // Depth 18 is beyond every rung of the ladder; the time cap is what
        // actually binds on a phone, and 1.5 s of Stockfish is still a
        // stronger opinion than anything else in the app.
        const SearchLimits(depth: 18, moveTime: Duration(milliseconds: 1500)),
      );
    }
    return (
      IsolateEngine(),
      // The best the Dart search can do without stalling the game. Depth 6
      // takes ten seconds on a laptop; this reaches 5.
      const SearchLimits(depth: 6, moveTime: Duration(milliseconds: 2000)),
    );
  }
}
