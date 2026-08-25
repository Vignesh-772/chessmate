import 'package:dartchess/dartchess.dart';

import '../../core/chess/moves.dart';
import 'engine_adapter.dart';
import 'evaluation.dart';

/// Thrown internally to unwind a search that has run out of time or nodes.
/// Never escapes [DartEngine.search].
class _SearchAborted implements Exception {
  const _SearchAborted();
}

/// A negamax search with alpha-beta pruning, quiescence, and iterative
/// deepening.
///
/// Deliberately ours rather than Stockfish for the early levels: it is enough
/// strength for most of the ladder, it has no licensing consequences, and it
/// gives us exact control over the ranked move list the difficulty ladder needs
/// in order to choose a worse move on purpose. Stockfish slots in behind the
/// same [EngineAdapter] for the top levels.
class DartEngine implements EngineAdapter {
  @override
  String get name => 'ChessMate (Dart alpha-beta)';

  int _nodes = 0;
  DateTime? _deadline;
  int? _nodeCeiling;
  bool _stopRequested = false;

  @override
  Future<void> init() async {}

  @override
  Future<void> newGame() async {}

  @override
  Future<void> stop() async {
    _stopRequested = true;
  }

  @override
  Future<void> dispose() async {}

  @override
  Future<SearchResult> search(
    Position position, {
    SearchLimits limits = SearchLimits.quick,
    int multiPv = 1,
  }) async {
    final started = DateTime.now();
    _nodes = 0;
    _stopRequested = false;
    _deadline = limits.moveTime == null ? null : started.add(limits.moveTime!);
    _nodeCeiling = limits.maxNodes;

    final rootMoves = legalMoves(position);
    if (rootMoves.isEmpty) {
      return SearchResult(
        ranked: const [],
        depth: 0,
        nodes: 0,
        elapsed: DateTime.now().difference(started),
      );
    }

    final maxDepth = limits.depth ?? 64;
    var ordered = _orderMoves(position, rootMoves);
    List<ScoredMove> best = [
      for (final m in ordered) ScoredMove(move: m, score: 0),
    ];
    var completedDepth = 0;

    // Iterative deepening. Each completed depth replaces the previous answer;
    // an aborted depth is discarded entirely, because a partially searched ply
    // ranks moves by which happened to be examined first.
    for (var depth = 1; depth <= maxDepth; depth++) {
      try {
        final scored = _searchRoot(position, ordered, depth, multiPv);
        scored.sort((a, b) => b.score.compareTo(a.score));
        best = scored;
        completedDepth = depth;
        ordered = [for (final s in scored) s.move];

        // A forced mate is not going to be improved on by looking deeper.
        if (best.first.isMate && best.first.mateIn! > 0) break;
      } on _SearchAborted {
        break;
      }
    }

    return SearchResult(
      ranked: best,
      depth: completedDepth,
      nodes: _nodes,
      elapsed: DateTime.now().difference(started),
    );
  }

  List<ScoredMove> _searchRoot(
    Position position,
    List<NormalMove> moves,
    int depth,
    int multiPv,
  ) {
    // With multiPv > 1 every root move needs an exact score, so alpha stays
    // open. With multiPv == 1 we only need the best, so alpha may narrow and
    // the search prunes far harder.
    var alpha = -mateScore * 2;
    const beta = mateScore * 2;
    final out = <ScoredMove>[];

    for (final move in moves) {
      final child = position.playUnchecked(move);
      final score = -_negamax(child, depth - 1, -beta, -alpha, 1);
      out.add(_toScoredMove(move, score));
      if (multiPv <= 1 && score > alpha) alpha = score;
    }
    return out;
  }

  ScoredMove _toScoredMove(NormalMove move, int score) {
    // Mate scores are stored as mateScore minus the ply at which mate occurs,
    // so a score near the extreme means a forced mate and the gap is distance.
    if (score.abs() > mateScore - 1000) {
      final pliesToMate = mateScore - score.abs();
      final movesToMate = (pliesToMate + 1) ~/ 2;
      return ScoredMove(
        move: move,
        score: score,
        mateIn: score > 0 ? movesToMate : -movesToMate,
      );
    }
    return ScoredMove(move: move, score: score);
  }

  int _negamax(Position pos, int depth, int alpha, int beta, int ply) {
    _tick();

    final moves = legalMoves(pos);
    if (moves.isEmpty) {
      // Mate is scored relative to ply so that a mate in 1 outranks a mate in 3
      // and the engine actually finishes the job instead of shuffling.
      return pos.isCheck ? -mateScore + ply : 0;
    }
    if (depth <= 0) return _quiesce(pos, alpha, beta, ply);

    var bestScore = -mateScore * 2;
    for (final move in _orderMoves(pos, moves)) {
      final score = -_negamax(
        pos.playUnchecked(move),
        depth - 1,
        -beta,
        -alpha,
        ply + 1,
      );
      if (score > bestScore) bestScore = score;
      if (bestScore > alpha) alpha = bestScore;
      if (alpha >= beta) break; // opponent would never allow this line
    }
    return bestScore;
  }

  /// Search only forcing moves past the horizon, so the engine does not stop
  /// counting in the middle of an exchange and think it is a pawn up.
  int _quiesce(Position pos, int alpha, int beta, int ply) {
    _tick();

    final standPat = evaluateForSideToMove(pos);
    if (standPat >= beta) return beta;
    if (standPat > alpha) alpha = standPat;

    // Depth is bounded implicitly: captures and promotions run out.
    final captures = [
      for (final m in legalMoves(pos))
        if (isCapture(pos, m) || m.promotion != null) m,
    ];

    for (final move in _orderMoves(pos, captures)) {
      final score = -_quiesce(pos.playUnchecked(move), -beta, -alpha, ply + 1);
      if (score >= beta) return beta;
      if (score > alpha) alpha = score;
    }
    return alpha;
  }

  /// Most-valuable-victim / least-valuable-attacker, with promotions first.
  /// Ordering is what makes alpha-beta actually prune.
  List<NormalMove> _orderMoves(Position pos, List<NormalMove> moves) {
    int rank(NormalMove m) {
      var score = 0;
      if (m.promotion != null) {
        score += 9000 + centipawnValues[m.promotion]!;
      }
      final victim = pos.board.roleAt(m.to);
      if (victim != null) {
        final attacker = pos.board.roleAt(m.from) ?? Role.pawn;
        score +=
            8000 + centipawnValues[victim]! * 10 - centipawnValues[attacker]!;
      } else if (isCapture(pos, m)) {
        score += 8000 + centipawnValues[Role.pawn]! * 10; // en passant
      }
      return score;
    }

    final copy = [...moves];
    copy.sort((a, b) => rank(b).compareTo(rank(a)));
    return copy;
  }

  /// Node accounting and the only place a search gives up.
  void _tick() {
    _nodes++;
    if (_stopRequested) throw const _SearchAborted();
    if (_nodeCeiling != null && _nodes >= _nodeCeiling!) {
      throw const _SearchAborted();
    }
    // Checking the wall clock on every node would dominate the profile.
    if (_deadline != null && (_nodes & 1023) == 0) {
      if (DateTime.now().isAfter(_deadline!)) throw const _SearchAborted();
    }
  }
}
