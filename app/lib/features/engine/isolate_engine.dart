import 'package:dartchess/dartchess.dart';
import 'package:flutter/foundation.dart';

import 'dart_engine.dart';
import 'engine_adapter.dart';

/// Everything the worker needs, in a form that can cross an isolate boundary.
typedef _Request = (
  String fen,
  int? depth,
  int? moveTimeMs,
  int? maxNodes,
  int multiPv,
);

/// Ranked moves plus search statistics, as plain data.
typedef _Response = (
  List<(String, int, int?)> moves,
  int depth,
  int nodes,
  int elapsedUs,
);

/// Runs the search in a background isolate.
///
/// A depth-6 search takes seconds on a phone, and on the UI thread that is a
/// frozen board: no animation, no scrolling, no way to resign. Only plain data
/// crosses the boundary — a FEN in, UCI strings out — because that is cheap to
/// copy and keeps the worker free of any dependency on app state.
class IsolateEngine implements EngineAdapter {
  @override
  String get name => 'ChessMate (Dart alpha-beta, background isolate)';

  /// Incremented on [stop] so a result from an abandoned search can be
  /// recognised and discarded.
  int _generation = 0;

  @override
  Future<void> init() async {}

  @override
  Future<void> newGame() async {}

  /// Best effort. The worker cannot currently be interrupted mid-search, so
  /// this marks the in-flight result as stale rather than killing it; the
  /// search still ends on its own limits within a few seconds. A long-lived
  /// isolate with a control port would make this immediate — worth doing if a
  /// level's move time ever grows past a few seconds.
  @override
  Future<void> stop() async {
    _generation++;
  }

  @override
  Future<void> dispose() async {
    _generation++;
  }

  @override
  Future<SearchResult> search(
    Position position, {
    SearchLimits limits = SearchLimits.quick,
    int multiPv = 1,
  }) async {
    final generation = _generation;
    final response = await compute(_searchWorker, (
      position.fen,
      limits.depth,
      limits.moveTime?.inMilliseconds,
      limits.maxNodes,
      multiPv,
    ), debugLabel: 'chess-search');

    if (generation != _generation) {
      // A stop() landed while we were searching; the caller has moved on.
      return const SearchResult(
        ranked: [],
        depth: 0,
        nodes: 0,
        elapsed: Duration.zero,
      );
    }

    final (moves, depth, nodes, elapsedUs) = response;
    return SearchResult(
      ranked: [
        for (final (uci, score, mateIn) in moves)
          ScoredMove(
            move: NormalMove.fromUci(uci),
            score: score,
            mateIn: mateIn,
          ),
      ],
      depth: depth,
      nodes: nodes,
      elapsed: Duration(microseconds: elapsedUs),
    );
  }
}

/// Top-level so it can be sent to an isolate.
Future<_Response> _searchWorker(_Request request) async {
  final (fen, depth, moveTimeMs, maxNodes, multiPv) = request;
  final position = Chess.fromSetup(Setup.parseFen(fen));
  final result = await DartEngine().search(
    position,
    limits: SearchLimits(
      depth: depth,
      moveTime: moveTimeMs == null ? null : Duration(milliseconds: moveTimeMs),
      maxNodes: maxNodes,
    ),
    multiPv: multiPv,
  );
  return (
    [for (final m in result.ranked) (m.move.uci, m.score, m.mateIn)],
    result.depth,
    result.nodes,
    result.elapsed.inMicroseconds,
  );
}
