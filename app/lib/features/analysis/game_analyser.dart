import 'package:dartchess/dartchess.dart';

import '../../core/chess/moves.dart';
import '../engine/engine_adapter.dart';
import '../engine/evaluation.dart';
import 'move_quality.dart';

/// One move of a finished game, with the engine's verdict on it.
class MoveAssessment {
  const MoveAssessment({
    required this.ply,
    required this.move,
    required this.san,
    required this.mover,
    required this.quality,
    required this.scoreBefore,
    required this.scoreAfter,
    required this.bestMove,
    required this.bestSan,
    this.mateInForWhite,
    this.note,
  });

  /// Zero-based half-move number.
  final int ply;
  final NormalMove move;
  final String san;
  final Side mover;
  final MoveQuality quality;

  /// Both from [mover]'s point of view, in centipawns.
  final int scoreBefore;
  final int scoreAfter;

  /// What the engine would have played. Null when the move played was best.
  final NormalMove? bestMove;
  final String? bestSan;

  /// Distance to a forced mate after this move, from White's point of view:
  /// positive means White mates, negative means Black does, `0` means mate is
  /// already on the board, and null means there is no forced mate. Stored
  /// rather than inferred from the score, because recognising a mate by
  /// "score is enormous" is the kind of threshold that rots.
  final int? mateInForWhite;

  /// A plain-English sentence, present only when there is something worth
  /// saying. Silence is better than "this was slightly inaccurate" on every
  /// move of a casual game.
  final String? note;

  int get centipawnLoss => scoreBefore - scoreAfter;

  /// Move number as a player counts them: ply 0 and 1 are both move 1.
  int get moveNumber => (ply ~/ 2) + 1;
}

/// Progress while a game is being analysed.
class AnalysisProgress {
  const AnalysisProgress(this.completed, this.total);
  final int completed;
  final int total;
  double get fraction => total == 0 ? 1 : completed / total;
}

/// Reviews a finished game move by move.
class GameAnalyser {
  GameAnalyser({required this.engine, this.limits = _defaultLimits});

  static const _defaultLimits = SearchLimits(
    depth: 10,
    moveTime: Duration(milliseconds: 400),
  );

  final EngineAdapter engine;
  final SearchLimits limits;

  /// Analyses the moves of a game.
  ///
  /// [positions] must contain the position before every move plus the final
  /// position, so it is one longer than [moves].
  ///
  /// Each position is searched exactly once: the search after move *i* is the
  /// same search as the one before move *i+1*. Analysing an eighty-ply game
  /// therefore costs eighty-one searches, not a hundred and sixty.
  Stream<AnalysisProgress> analyse({
    required List<Position> positions,
    required List<NormalMove> moves,
    required List<String> sans,
    required List<MoveAssessment> into,
  }) async* {
    assert(
      positions.length == moves.length + 1,
      'positions must include the final position',
    );

    final results = <SearchResult>[];
    for (var i = 0; i < positions.length; i++) {
      results.add(await engine.search(positions[i], limits: limits));
      yield AnalysisProgress(i + 1, positions.length);
    }

    for (var i = 0; i < moves.length; i++) {
      into.add(
        assess(
          ply: i,
          before: positions[i],
          after: positions[i + 1],
          move: moves[i],
          san: sans[i],
          beforeResult: results[i],
          afterResult: results[i + 1],
        ),
      );
    }
  }

  /// Grades one move from the searches either side of it.
  ///
  /// Public and static because the live coach grades a move the moment it is
  /// played, from the same two searches this review runs after the game. One
  /// grader, so a move cannot be "Good" on the board and "Inaccuracy" in the
  /// review of the same game.
  static MoveAssessment assess({
    required int ply,
    required Position before,
    required Position after,
    required NormalMove move,
    required String san,
    required SearchResult beforeResult,
    required SearchResult afterResult,
  }) {
    final mover = before.turn;
    final best = beforeResult.best;

    // Scores are reported from the point of view of whoever is to move, so the
    // score after our move belongs to the opponent and has to be negated to
    // stay in the mover's frame.
    final scoreBefore = best?.score ?? 0;
    final scoreAfter = _scoreForMover(after, afterResult);

    final playedWasBest = best != null && best.move.uci == move.uci;
    final quality = classify(
      bestScore: scoreBefore,
      playedScore: scoreAfter,
      playedWasBest: playedWasBest,
    );

    String? bestSan;
    if (!playedWasBest && best != null) {
      bestSan = before.makeSan(best.move).$2;
    }

    return MoveAssessment(
      ply: ply,
      move: move,
      san: san,
      mover: mover,
      quality: quality,
      scoreBefore: scoreBefore,
      scoreAfter: scoreAfter,
      bestMove: playedWasBest ? null : best?.move,
      bestSan: bestSan,
      mateInForWhite: _mateInForWhite(after, afterResult),
      note: _note(
        quality: quality,
        before: before,
        after: after,
        move: move,
        bestSan: bestSan,
        beforeResult: beforeResult,
        afterResult: afterResult,
      ),
    );
  }

  /// Forced-mate distance from White's point of view, or null.
  static int? _mateInForWhite(Position after, SearchResult afterResult) {
    if (after.isCheckmate) return 0;
    final reply = afterResult.best;
    if (reply == null || !reply.isMate) return null;
    // reply.mateIn is from the point of view of whoever is to move in `after`.
    return after.turn == Side.white ? reply.mateIn : -reply.mateIn!;
  }

  /// The evaluation of [after] expressed from the point of view of the side
  /// that just moved.
  static int _scoreForMover(Position after, SearchResult afterResult) {
    final best = afterResult.best;
    if (best != null) return -best.score;

    // No legal replies: the move ended the game.
    if (after.isCheckmate) return mateScore; // the mover delivered it
    return 0; // stalemate or a dead position
  }

  static String? _note({
    required MoveQuality quality,
    required Position before,
    required Position after,
    required NormalMove move,
    required String? bestSan,
    required SearchResult beforeResult,
    required SearchResult afterResult,
  }) {
    // Missing a forced mate is worth saying however small the eval swing looks.
    final bestBefore = beforeResult.best;
    if (bestBefore != null &&
        bestBefore.isMate &&
        bestBefore.mateIn! > 0 &&
        bestBefore.move.uci != move.uci) {
      final n = bestBefore.mateIn!;
      return 'Missed mate in $n with ${bestSan ?? bestBefore.move.uci}.';
    }

    final reply = afterResult.best;
    if (reply != null && reply.isMate && reply.mateIn! > 0) {
      return 'Allows mate in ${reply.mateIn}.';
    }

    if (!quality.isBad) return null;

    // If the opponent's best answer is a capture, name what it wins — that is
    // the concrete thing the player wants to know.
    if (reply != null && isCapture(after, reply.move)) {
      final victim = after.board.roleAt(reply.move.to);
      if (victim != null && centipawnValues[victim]! >= 300) {
        final square = reply.move.to.name;
        return 'Leaves the ${victim.name} on $square hanging.';
      }
    }

    if (bestSan != null) return '$bestSan was stronger.';
    return null;
  }
}
