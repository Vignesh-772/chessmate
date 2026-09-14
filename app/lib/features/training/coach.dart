import 'dart:async';

import 'package:dartchess/dartchess.dart';
import 'package:flutter/foundation.dart';

import '../analysis/game_analyser.dart';
import '../engine/engine_adapter.dart';
import 'coach_commentary.dart';

/// A live coach: grades each coached move as soon as it is made, and reveals
/// what the best move in that position would have been.
///
/// This is the review screen brought forward to the moment it is useful.
/// Reviewing a game afterwards tells you that move 23 was a mistake, long
/// after you can remember why you played it. Grading it while the position
/// is still fresh, with the better move drawn beside it, is what actually
/// changes what somebody plays next time.
///
/// Nothing is shown *before* a move, deliberately. A coach that names the
/// best move in advance is an answer key: you copy it, win or lose, and learn
/// nothing about your own judgement. Being told afterwards is what a lesson
/// looks like. (The hint button still exists for the player who wants to
/// ask; that is a choice each time, not a running commentary.)
///
/// The coach never decides anything — the pages own the game, the coach only
/// has opinions about it — and it never sends `stop` to its engine. At the
/// top of the ladder its engine is the opponent's Stockfish, which is one per
/// process (ADR 0007) and runs searches one at a time; a coach that stopped
/// "its" search would be aborting the opponent's. It queues behind instead,
/// and drops any result for a position the board has moved past.
class Coach extends ChangeNotifier {
  Coach({
    required this.engine,
    required this.coached,
    required this.limits,
    this.debounce = const Duration(milliseconds: 150),
  });

  /// Possibly shared with the opponent. See the note above.
  final EngineAdapter engine;

  /// Whose moves get graded. Against the computer that is the player; on a
  /// shared phone it is both sides.
  final Set<Side> coached;

  /// How hard the coach looks. Set by whoever chose the engine, because the
  /// same budget is a strong search on Stockfish and a shallow one on the
  /// Dart engine — see `EngineProvider.forCoach`.
  final SearchLimits limits;

  final Duration debounce;

  MoveAssessment? _verdict;

  /// The grade of the last coached move, with the move that was best. Stays
  /// up through the opponent's reply — that is when there is time to read it
  /// — and is replaced by the next coached move, or cleared by a takeback.
  MoveAssessment? get verdict => _verdict;

  String? _summary;

  /// The verdict's cost in sentences, without naming the better move. Null
  /// whenever [verdict] is.
  String? get summary => _summary;

  String? _explanation;

  /// The full verdict — what was better, and why. Null whenever [verdict]
  /// is; shown only once [reveal] has been asked for.
  String? get explanation => _explanation;

  bool _revealed = false;

  /// Whether the player has asked to see the better move for this verdict.
  /// Reset for every new verdict: each move is asked about separately, so
  /// the answer never becomes a running commentary.
  bool get revealed => _revealed;

  /// Show the better move for the current verdict, on the panel and the
  /// board.
  void reveal() {
    if (_verdict == null || _revealed) return;
    _revealed = true;
    notifyListeners();
  }

  /// True while a coached move is waiting for its grade.
  bool get isGrading => _toGrade.isNotEmpty;

  bool _searching = false;

  /// True while a search is in flight.
  bool get isThinking => _searching;

  String? _followingFen;
  bool _started = false;
  bool _disposed = false;
  Timer? _pending;

  /// Bumped whenever the followed position changes. A search carries the
  /// value it began with, and its result is dropped if the count has moved on.
  int _generation = 0;

  /// Recent searches by FEN, oldest first. Grading a move needs the search
  /// either side of it, and the search after one move is the search before
  /// the next, so each position is searched once however it is reached.
  final _results = <String, SearchResult>{};
  static const _remembered = 8;

  /// Coached moves not yet graded, oldest first.
  ///
  /// A queue rather than a slot because the board does not wait for the
  /// coach. At the bottom of the ladder the computer answers in a quarter of
  /// a second, well inside the coach's search; a slot that only held the
  /// latest move would grade the player's move only when the opponent was
  /// slow, which is a grade nobody can rely on.
  final _toGrade = <_Pending>[];

  /// The move to draw on [position] as "this was best": the last verdict's
  /// better move, once asked for, while the piece it belongs to is still
  /// where it was.
  ///
  /// Null until [reveal], null once that piece has moved — an arrow from an
  /// empty square is a puzzle, not a lesson — and null when the move played
  /// *was* best, since there is nothing to reveal.
  NormalMove? revealFor(Position position) {
    if (!_revealed) return null;
    final best = _verdict?.bestMove;
    if (best == null) return null;
    final piece = position.board.pieceAt(best.from);
    if (piece == null || piece.color != _verdict!.mover) return null;
    return best;
  }

  /// Follow [position] as the live game. A no-op if it already is, so a page
  /// can call this from every build without triggering a search per frame.
  ///
  /// The position is searched now, quietly, so that when the coached side
  /// moves the grade needs one more search rather than two. Reaching a
  /// position any way other than [played] — a takeback, a new game, the coach
  /// being switched on — means whatever was graded no longer describes the
  /// board, so the verdict goes with it.
  void follow(Position position) {
    if (_disposed || position.fen == _followingFen) return;
    _toGrade.clear();
    _verdict = null;
    _summary = null;
    _explanation = null;
    _revealed = false;
    _lookAt(position);
  }

  /// A move was made. Grades it if the mover is coached, and follows [after].
  void played({
    required int ply,
    required Position before,
    required NormalMove move,
    required String san,
    required Position after,
  }) {
    if (_disposed) return;
    if (coached.contains(before.turn)) {
      _toGrade.add(
        _Pending(ply: ply, before: before, move: move, san: san, after: after),
      );
    }
    _lookAt(after);
  }

  /// Forget everything, as at the start of a new game.
  void reset() {
    _generation++;
    _pending?.cancel();
    _pending = null;
    _followingFen = null;
    _results.clear();
    _toGrade.clear();
    _searching = false;
    _verdict = null;
    _summary = null;
    _explanation = null;
    _revealed = false;
    notifyListeners();
  }

  void _lookAt(Position position) {
    _generation++;
    _pending?.cancel();
    _followingFen = position.fen;
    _searching = false;
    notifyListeners();

    final generation = _generation;
    _pending = Timer(debounce, () => _run(position, generation));
  }

  Future<void> _run(Position position, int generation) async {
    if (_disposed || generation != _generation) return;

    try {
      if (!_started) {
        await engine.init();
        if (_disposed) return;
        _started = true;
      }
      // No `stop()` here, ever: see the class note.

      _searching = true;
      notifyListeners();

      // Grades first, and every one that is owed. A move made before the
      // coach had looked at the position it came from, or one the board
      // has already moved past, is graded from the same two searches it
      // would have been anyway — they are just run now. A grade that is only
      // sometimes given is one nobody trusts.
      while (_toGrade.isNotEmpty) {
        final pending = _toGrade.first;
        final before = await _resultFor(pending.before);
        if (_disposed || generation != _generation) return;
        final after = await _resultFor(pending.after);
        if (_disposed || generation != _generation) return;
        _toGrade.removeAt(0);
        final verdict = GameAnalyser.assess(
          ply: pending.ply,
          before: pending.before,
          after: pending.after,
          move: pending.move,
          san: pending.san,
          beforeResult: before,
          afterResult: after,
        );
        _verdict = verdict;
        _summary = summarize(verdict);
        _explanation = explain(verdict, before: pending.before);
        _revealed = false;
        notifyListeners();
      }

      // Then the position on the board, so the next grade is one search
      // away rather than two. Nothing is shown for it.
      await _resultFor(position);
      if (_disposed || generation != _generation) return;

      _searching = false;
      notifyListeners();
    } on Object {
      // A coach that has nothing to say is not a reason to interrupt a game.
      if (_disposed) return;
      _searching = false;
      notifyListeners();
    }
  }

  /// A finished game has no best move, and no engine needs asking to know it.
  Future<SearchResult> _search(Position position) {
    if (position.isGameOver) {
      return Future.value(
        const SearchResult(
          ranked: [],
          depth: 0,
          nodes: 0,
          elapsed: Duration.zero,
        ),
      );
    }
    return engine.search(position, limits: limits, multiPv: 1);
  }

  /// The search for [position], run now if it has not been already.
  Future<SearchResult> _resultFor(Position position) async {
    final fen = position.fen;
    if (_results[fen] case final known?) return known;
    final result = await _search(position);
    // Insertion order is age, so the first key is the oldest.
    if (_results.length >= _remembered) _results.remove(_results.keys.first);
    _results[fen] = result;
    return result;
  }

  @override
  void dispose() {
    _disposed = true;
    _pending?.cancel();
    // dispose, not stop: stopping a shared engine would abort the opponent's
    // search. Stockfish's dispose is a deliberate no-op (ADR 0007), and the
    // Dart engine's only marks its in-flight result stale.
    unawaited(engine.dispose().catchError((_) {}));
    super.dispose();
  }
}

class _Pending {
  const _Pending({
    required this.ply,
    required this.before,
    required this.move,
    required this.san,
    required this.after,
  });

  final int ply;
  final Position before;
  final NormalMove move;
  final String san;
  final Position after;
}
