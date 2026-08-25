import 'dart:async';
import 'dart:isolate';

import 'package:dartchess/dartchess.dart';

import 'engine_adapter.dart';

import 'package:chessmate_engine/chessmate_engine.dart';

import 'uci.dart';

/// Reads engine output forever and forwards it to the app.
///
/// This runs in its own isolate because [StockfishBindings.readLine] blocks the
/// calling thread until the engine speaks. Blocking a Dart isolate is only safe
/// when that isolate exists to be blocked.
void _readerEntry(SendPort out) {
  final bindings = StockfishBindings.open();
  while (true) {
    final line = bindings.readLine();
    if (line == null) break;
    out.send(line);
  }
  out.send(null); // engine has stopped
}

/// Stockfish, behind the same [EngineAdapter] the Dart search implements.
///
/// **There is exactly one engine per process.** Stockfish keeps its thread
/// pool, transposition table and options in globals, so a second instance would
/// not be a second engine — it would be the same one, reconfigured underneath
/// the first. The constructor therefore returns a shared instance rather than
/// letting callers create engines that quietly alias each other.
///
/// See docs/adr/0007-stockfish-11.md for why this is Stockfish 11 rather than
/// the current release.
class StockfishEngine implements EngineAdapter {
  StockfishEngine._();

  static final StockfishEngine _instance = StockfishEngine._();

  factory StockfishEngine() => _instance;

  /// One thread and a small hash. A hot phone is a phone whose owner quits: the
  /// ladder's strength comes from search time, and extra threads buy far less
  /// than they cost in battery and thermal throttling.
  int threads = 1;
  int hashMb = 32;

  @override
  String get name => 'Stockfish 11';

  StockfishBindings? _bindings;
  Isolate? _reader;
  ReceivePort? _port;
  final _lines = StreamController<String>.broadcast();

  bool _ready = false;
  Future<void>? _inFlight;

  @override
  Future<void> init() async {
    if (_ready) return;

    final bindings = StockfishBindings.open();
    _bindings = bindings;
    bindings.start();

    final port = ReceivePort();
    _port = port;
    _reader = await Isolate.spawn(_readerEntry, port.sendPort);
    port.listen((message) {
      if (message is String) {
        if (!_lines.isClosed) _lines.add(message);
      } else if (!_lines.isClosed) {
        _lines.close();
      }
    });

    // Subscribe before sending, or a fast engine can answer before we listen.
    final handshake = _expect((l) => l.trim() == 'uciok');
    bindings.send('uci');
    await handshake;

    bindings.send('setoption name Threads value $threads');
    bindings.send('setoption name Hash value $hashMb');
    await _isReady();
    _ready = true;
  }

  @override
  Future<void> newGame() async {
    await init();
    _bindings!.send('ucinewgame');
    await _isReady();
  }

  @override
  Future<void> stop() async {
    _bindings?.send('stop');
  }

  /// Deliberately does nothing.
  ///
  /// Shutting the engine down is terminal for the whole process — Stockfish
  /// cannot be restarted once its UCI loop exits — so a screen closing must not
  /// take the engine with it. Use [stop] to abandon a search, and [terminate]
  /// only when the app itself is going away.
  @override
  Future<void> dispose() async {}

  /// Stops the engine permanently. Nothing can restart it afterwards.
  Future<void> terminate() async {
    if (!_ready) return;
    _bindings?.shutdown();
    _reader?.kill(priority: Isolate.immediate);
    _port?.close();
    if (!_lines.isClosed) await _lines.close();
    _ready = false;
  }

  @override
  Future<SearchResult> search(
    Position position, {
    SearchLimits limits = SearchLimits.quick,
    int multiPv = 1,
  }) async {
    await init();

    // One search at a time: the engine has a single position and a single
    // output stream, so overlapping searches would interleave their info lines.
    final previous = _inFlight;
    final mine = Completer<void>();
    _inFlight = mine.future;
    if (previous != null) {
      await previous;
    }
    try {
      return await _search(position, limits, multiPv);
    } finally {
      mine.complete();
    }
  }

  Future<SearchResult> _search(
    Position position,
    SearchLimits limits,
    int multiPv,
  ) async {
    final bindings = _bindings!;
    final started = DateTime.now();
    final infos = <UciInfo>[];
    final finished = Completer<String?>();

    final subscription = _lines.stream.listen((line) {
      final info = UciParser.parseInfo(line);
      if (info != null) {
        infos.add(info);
        return;
      }
      if (line.startsWith('bestmove') && !finished.isCompleted) {
        finished.complete(UciParser.parseBestMove(line));
      }
    });

    bindings.send('setoption name MultiPV value ${multiPv < 1 ? 1 : multiPv}');
    bindings.send('position fen ${position.fen}');
    bindings.send(_goCommand(limits));

    String? bestMove;
    try {
      bestMove = await finished.future.timeout(_deadlineFor(limits));
    } on TimeoutException {
      // Never leave the engine searching: the next call would see this search's
      // output and answer the wrong question.
      bindings.send('stop');
      bestMove = await finished.future.timeout(
        const Duration(seconds: 5),
        onTimeout: () => null,
      );
    } finally {
      await subscription.cancel();
    }

    var ranked = UciParser.rank(infos);
    if (bestMove == null) {
      // `bestmove (none)` — the position has no legal moves.
      ranked = const [];
    } else if (ranked.isEmpty) {
      // A search cut short before any info line still tells us the move.
      ranked = [ScoredMove(move: NormalMove.fromUci(bestMove), score: 0)];
    } else if (ranked.first.move.uci != bestMove) {
      // Trust `bestmove` over MultiPV ordering when they disagree, which they
      // can if the last iteration was interrupted part-way through.
      final index = ranked.indexWhere((m) => m.move.uci == bestMove);
      if (index > 0) {
        final promoted = ranked.removeAt(index);
        ranked.insert(0, promoted);
      }
    }

    final deepest = infos.isEmpty
        ? 0
        : infos.map((i) => i.depth).reduce((a, b) => a > b ? a : b);
    final nodes = infos.isEmpty ? 0 : (infos.last.nodes ?? 0);

    return SearchResult(
      ranked: ranked,
      depth: deepest,
      nodes: nodes,
      elapsed: DateTime.now().difference(started),
    );
  }

  String _goCommand(SearchLimits limits) {
    final parts = <String>['go'];
    if (limits.depth != null) parts.addAll(['depth', '${limits.depth}']);
    if (limits.moveTime != null) {
      parts.addAll(['movetime', '${limits.moveTime!.inMilliseconds}']);
    }
    if (limits.maxNodes != null) parts.addAll(['nodes', '${limits.maxNodes}']);
    return parts.join(' ');
  }

  /// How long to wait before assuming something has gone wrong. Generous:
  /// a missed `bestmove` is a bug, not something to paper over with a short
  /// timeout that turns a slow search into a lost move.
  Duration _deadlineFor(SearchLimits limits) {
    final budget = limits.moveTime ?? const Duration(seconds: 10);
    return budget + const Duration(seconds: 10);
  }

  Future<void> _isReady() async {
    final ready = _expect((l) => l.trim() == 'readyok');
    _bindings!.send('isready');
    await ready;
  }

  Future<String> _expect(
    bool Function(String) matches, {
    Duration timeout = const Duration(seconds: 15),
  }) => _lines.stream.firstWhere(matches).timeout(timeout);
}
