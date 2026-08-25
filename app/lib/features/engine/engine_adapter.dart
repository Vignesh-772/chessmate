import 'package:dartchess/dartchess.dart';

/// What bounds a search. At least one bound must be set, or the engine would
/// think forever.
class SearchLimits {
  const SearchLimits({this.depth, this.moveTime, this.maxNodes})
    : assert(
        depth != null || moveTime != null || maxNodes != null,
        'a search needs at least one limit',
      );

  final int? depth;
  final Duration? moveTime;
  final int? maxNodes;

  static const quick = SearchLimits(moveTime: Duration(milliseconds: 200));
}

/// A move with the engine's opinion of it, in centipawns from the point of view
/// of the side to move. Positive is good for the mover.
class ScoredMove {
  const ScoredMove({required this.move, required this.score, this.mateIn});

  final NormalMove move;
  final int score;

  /// Moves to mate when the score is a forced mate. Positive means the mover
  /// delivers it, negative means the mover receives it.
  final int? mateIn;

  bool get isMate => mateIn != null;

  @override
  String toString() => '${move.uci}(${isMate ? "#$mateIn" : score})';
}

/// The outcome of a search. [ranked] is ordered best-first and is never empty
/// unless the position has no legal moves.
class SearchResult {
  const SearchResult({
    required this.ranked,
    required this.depth,
    required this.nodes,
    required this.elapsed,
  });

  final List<ScoredMove> ranked;
  final int depth;
  final int nodes;
  final Duration elapsed;

  ScoredMove? get best => ranked.isEmpty ? null : ranked.first;
}

/// A chess engine.
///
/// Shaped so a UCI process satisfies it as naturally as an in-process search:
/// [multiPv] is UCI's MultiPV, and [SearchLimits] maps onto `go depth` and
/// `go movetime`. That is what lets the engine behind this interface change —
/// today a Dart search, later Stockfish — without the difficulty ladder or the
/// UI noticing. See docs/adr/0006-engine-adapter.md.
abstract interface class EngineAdapter {
  /// Human-readable engine name, for diagnostics and the about screen.
  String get name;

  Future<void> init();

  /// Reset any state carried between games (killers, history, hash).
  Future<void> newGame();

  /// Search [position] and return moves ranked best-first.
  ///
  /// [multiPv] asks for that many ranked alternatives. The difficulty ladder
  /// needs several so it can deliberately choose a worse one; asking for 1 lets
  /// an engine prune much harder, so do not ask for more than you will use.
  Future<SearchResult> search(
    Position position, {
    SearchLimits limits,
    int multiPv,
  });

  /// Abandon the running search. Safe to call when nothing is running.
  Future<void> stop();

  Future<void> dispose();
}
