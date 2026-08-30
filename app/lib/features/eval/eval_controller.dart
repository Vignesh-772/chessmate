import 'dart:async';

import 'package:dartchess/dartchess.dart';
import 'package:flutter/foundation.dart';

import '../engine/engine_adapter.dart';
import 'eval.dart';

/// Keeps an evaluation up to date as the position changes.
///
/// Two things make this more than a call to [EngineAdapter.search]:
///
/// The board can change faster than a search finishes — scrubbing the move
/// timeline changes it every few milliseconds — so requests are debounced, and
/// a result that arrives for a position no longer on screen is discarded rather
/// than shown. Without that last part the bar lands on whichever search
/// happened to finish last, which is not the same as the current position.
///
/// And the engine here is deliberately not the one playing the game. Stockfish
/// is one engine per process (ADR 0007): borrowing it for the bar would make
/// the opponent's move wait on the bar, or the bar stutter whenever the
/// opponent thinks. The bar runs on its own adapter, on a short budget, and the
/// game never notices it exists.
class EvalController extends ChangeNotifier {
  EvalController({
    required this.engine,
    this.limits = const SearchLimits(moveTime: Duration(milliseconds: 300)),
    this.debounce = const Duration(milliseconds: 150),
  });

  /// Not the engine playing the game. See the note above.
  final EngineAdapter engine;
  final SearchLimits limits;
  final Duration debounce;

  Eval? _eval;
  Eval? get eval => _eval;

  /// True while a search is in flight for the current position.
  bool get isThinking => _searching;
  bool _searching = false;

  bool _started = false;
  bool _disposed = false;
  Timer? _pending;

  /// Bumped whenever the position changes. A search carries the value it began
  /// with, and its result is dropped if the count has moved on since.
  int _generation = 0;

  /// Evaluate [position], replacing whatever was asked for before it.
  void evaluate(Position position) {
    if (_disposed) return;
    _generation++;
    _pending?.cancel();

    // A position with no moves has an answer already, and no search can improve
    // on it. Show it at once rather than after a debounce and a search.
    if (Eval.ofOutcome(position) case final decided?) {
      _searching = false;
      _set(decided);
      return;
    }

    final generation = _generation;
    _pending = Timer(debounce, () => _run(position, generation));
  }

  /// Forget the current evaluation, without asking for another.
  void clear() {
    _generation++;
    _pending?.cancel();
    _pending = null;
    _searching = false;
    _set(null);
  }

  Future<void> _run(Position position, int generation) async {
    if (_disposed || generation != _generation) return;

    try {
      if (!_started) {
        await engine.init();
        if (_disposed) return;
        _started = true;
      }
      // Whatever was running is for a position nobody is looking at.
      await engine.stop();
      if (_disposed || generation != _generation) return;

      _searching = true;
      notifyListeners();

      final result = await engine.search(position, limits: limits, multiPv: 1);
      if (_disposed || generation != _generation) return;

      _searching = false;
      _set(Eval.from(result, position));
    } on Object {
      // A bar that cannot be drawn is not a reason to interrupt a game. Leave
      // the last evaluation up rather than blanking it on a transient failure.
      if (_disposed) return;
      _searching = false;
      notifyListeners();
    }
  }

  void _set(Eval? value) {
    if (_eval == value) {
      notifyListeners();
      return;
    }
    _eval = value;
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _pending?.cancel();
    unawaited(engine.stop().then((_) => engine.dispose()).catchError((_) {}));
    super.dispose();
  }
}
