import 'package:dartchess/dartchess.dart';

import 'engine_adapter.dart';
import 'evaluation.dart';

/// One parsed `info` line from a UCI engine.
class UciInfo {
  const UciInfo({
    required this.multipv,
    required this.depth,
    required this.move,
    required this.score,
    required this.mateIn,
    this.nodes,
    this.timeMs,
  });

  final int multipv;
  final int depth;
  final String move;
  final int score;
  final int? mateIn;
  final int? nodes;
  final int? timeMs;
}

/// Parses UCI engine output.
///
/// Kept free of FFI so the protocol can be tested against captured engine
/// output on the host, without a device or a native library.
class UciParser {
  /// Parses an `info` line, or returns null if it carries no principal
  /// variation — engines emit plenty of progress lines with no move in them.
  static UciInfo? parseInfo(String line) {
    if (!line.startsWith('info ')) return null;
    final tokens = line.split(RegExp(r'\s+'));

    int? depth;
    var multipv = 1;
    int? cp;
    int? mate;
    int? nodes;
    int? timeMs;
    String? firstPvMove;

    for (var i = 0; i < tokens.length; i++) {
      switch (tokens[i]) {
        case 'depth':
          depth = int.tryParse(_at(tokens, i + 1) ?? '');
        case 'multipv':
          multipv = int.tryParse(_at(tokens, i + 1) ?? '') ?? 1;
        case 'nodes':
          nodes = int.tryParse(_at(tokens, i + 1) ?? '');
        case 'time':
          timeMs = int.tryParse(_at(tokens, i + 1) ?? '');
        case 'score':
          final kind = _at(tokens, i + 1);
          final value = int.tryParse(_at(tokens, i + 2) ?? '');
          if (kind == 'cp') cp = value;
          if (kind == 'mate') mate = value;
        case 'pv':
          // The principal variation runs to the end of the line; we only need
          // its first move, which is the move this line is about.
          firstPvMove = _at(tokens, i + 1);
      }
    }

    if (firstPvMove == null || depth == null) return null;
    if (cp == null && mate == null) return null;

    return UciInfo(
      multipv: multipv,
      depth: depth,
      move: firstPvMove,
      score: mate != null ? scoreForMate(mate) : cp!,
      mateIn: mate,
      nodes: nodes,
      timeMs: timeMs,
    );
  }

  /// `bestmove e2e4 ponder e7e5` -> `e2e4`. Null if the line is not a bestmove,
  /// or if the engine reports it has no move to make.
  static String? parseBestMove(String line) {
    if (!line.startsWith('bestmove')) return null;
    final tokens = line.split(RegExp(r'\s+'));
    final move = _at(tokens, 1);
    if (move == null || move == '(none)' || move == '0000') return null;
    return move;
  }

  /// Converts a UCI mate distance into the same centipawn scale [DartEngine]
  /// uses, so [ScoredMove.score] means the same thing whichever engine
  /// produced it and [MoveChooser] can compare them without special cases.
  static int scoreForMate(int mateIn) =>
      mateIn > 0 ? mateScore - mateIn : -(mateScore + mateIn);

  /// Folds a stream of info lines into a ranked result.
  ///
  /// Engines re-emit each MultiPV line every iteration, so later lines at a
  /// greater depth replace earlier ones for the same index.
  static List<ScoredMove> rank(Iterable<UciInfo> infos) {
    final deepest = <int, UciInfo>{};
    for (final info in infos) {
      final held = deepest[info.multipv];
      if (held == null || info.depth >= held.depth) {
        deepest[info.multipv] = info;
      }
    }
    final ordered = deepest.keys.toList()..sort();
    return [
      for (final index in ordered)
        ScoredMove(
          move: NormalMove.fromUci(deepest[index]!.move),
          score: deepest[index]!.score,
          mateIn: deepest[index]!.mateIn,
        ),
    ];
  }

  static String? _at(List<String> tokens, int index) =>
      index < tokens.length ? tokens[index] : null;
}
