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
}
