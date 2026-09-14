import 'dart:async';

import 'package:dartchess/dartchess.dart';
import 'package:uuid/uuid.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../core/go_home.dart';
import '../../core/haptics.dart';
import '../../core/settings.dart';
import '../../core/sound.dart';
import '../../core/config/app_config.dart';
import '../../core/firebase/telemetry.dart';
import '../../core/config/config_client.dart';
import '../analysis/analysis_page.dart';
import '../../core/storage/game_store.dart';
import '../board/chess_board.dart';
import '../board/game_stage.dart';
import '../engine/engine_adapter.dart';
import '../engine/engine_provider.dart';
import '../engine/isolate_engine.dart';
import '../eval/eval_bar.dart';
import '../eval/eval_controller.dart';
import '../training/coach.dart';
import '../training/coach_panel.dart';
import 'pgn_export.dart';

/// One ply of history, kept so a takeback can restore the exact prior position
/// rather than replaying the game from the start.
class _Ply {
  const _Ply({required this.before, required this.move, required this.san});
  final Position before;
  final NormalMove move;
  final String san;
}

/// Two players sharing one device. No engine, no network — this is the
/// shortest path to a board you can actually hold, and it exercises every rule
/// the server will later enforce.
class HotSeatPage extends StatefulWidget {
  const HotSeatPage({super.key, this.config, this.coach, this.coachEngine});

  /// Which features are on. Null means everything, which is what a test and a
  /// config outage both look like.
  final ConfigClient? config;

  /// Whether the game opens with the coach on. Null defers to the setting.
  final bool? coach;

  /// The engine behind the coach; a background Dart search unless a test
  /// injects one that answers at once.
  final EngineAdapter? coachEngine;

  @override
  State<HotSeatPage> createState() => _HotSeatPageState();
}

class _HotSeatPageState extends State<HotSeatPage> {
  Position _position = Chess.initial;
  final List<_Ply> _history = [];

  bool _flag(String name) => widget.config?.config.flag(name) ?? true;

  /// The same bar the other two boards have.
  ///
  /// Both players are looking at one screen here, so there is no side to give
  /// an advantage to — which is the only reason the bar is ever withheld. It
  /// was missing purely because this screen was written before it existed, and
  /// a setting called "Evaluation bar" that does nothing on one of three
  /// boards reads as a bug in the setting.
  EvalController? _eval;

  /// The position the bar was last asked about, so it is asked once per
  /// position rather than once per frame.
  String? _evaluatedFen;

  /// The coach, while it is switched on. Both sides are coached: two people
  /// sharing a phone are usually learning together, and the one not on move
  /// is looking at the same screen anyway.
  Coach? _coach;
  bool get _coaching => _coach != null;

  @override
  void initState() {
    super.initState();
    if (Settings.instance.evalBar && _flag(Feature.evalBar)) {
      _eval = EvalController(engine: IsolateEngine());
    }
    if (widget.coach ?? Settings.instance.coachByDefault) _startCoach();
    // The other two boards report a game; this one did not, so a feature two
    // people share a phone for was the one feature nobody could see any use
    // of. There is no level and no clock here — the kind is the whole fact.
    unawaited(Telemetry.startedGame(kind: 'hot_seat'));
  }

  void _startCoach() {
    // The panel listens for itself; this is for the arrow, which the board
    // takes from this page's build.
    final (engine, limits) = EngineProvider.forCoach();
    _coach = Coach(
      engine: widget.coachEngine ?? engine,
      coached: const {Side.white, Side.black},
      limits: widget.coachEngine == null ? limits : SearchLimits.quick,
    )..addListener(_coachChanged);
  }

  void _coachChanged() {
    if (mounted) setState(() {});
  }

  void _toggleCoach() {
    setState(() {
      if (_coaching) {
        _coach?.dispose();
        _coach = null;
      } else {
        _startCoach();
      }
    });
  }

  /// Points the coach at the live game. Driven from build like [_syncEval];
  /// moves go through [_onMove] so they can be graded, and this catches the
  /// rest — a takeback, a new game, the coach switched on mid-game.
  void _syncCoach() {
    final coach = _coach;
    if (coach == null) return;
    final position = _position;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) coach.follow(position);
    });
  }

  /// What the coach says was best last move, for the board's dashed arrow.
  NormalMove? get _reveal =>
      _previewPly != null ? null : _coach?.revealFor(_position);

  @override
  void dispose() {
    _eval?.dispose();
    _coach?.dispose();
    super.dispose();
  }

  /// Points the bar at whatever the board is showing. Driven from build so a
  /// path added later cannot forget it; deferred past the frame because a
  /// decided position answers at once, and notifying during build is an error.
  void _syncEval() {
    final controller = _eval;
    if (controller == null) return;
    final position = _shownPosition;
    if (position.fen == _evaluatedFen) return;
    _evaluatedFen = position.fen;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) controller.evaluate(position);
    });
  }

  /// Null while following the game; otherwise the ply being looked back at.
  int? _previewPly;

  /// What the board shows: the live position, or the one being looked back at.
  Position get _shownPosition {
    final ply = _previewPly;
    if (ply == null) return _position;
    return ply + 1 < _history.length ? _history[ply + 1].before : _position;
  }

  NormalMove? get _shownLastMove {
    final ply = _previewPly;
    if (ply == null) return _history.isEmpty ? null : _history.last.move;
    return _history[ply].move;
  }
  Side _orientation = Side.white;
  bool _autoFlip = false;
  bool _showThreats = Settings.instance.threatsByDefault;

  bool get _isOver => _terminationLabel(_position) != null;

  void _onMove(NormalMove move) {
    if (_isOver) return;
    final before = _position;
    final (next, san) = before.makeSan(move);

    setState(() {
      _position = next;
      _history.add(_Ply(before: before, move: move, san: san));
      if (_autoFlip) _orientation = next.turn;
    });
    _coach?.played(
      ply: _history.length - 1,
      before: before,
      move: move,
      san: san,
      after: next,
    );

    // Distinct feedback per event: a capture should not feel like a quiet move,
    // and check should not feel like either.
    // Sound and haptics carry the same three-way distinction, so the game is
    // legible with either one switched off.
    if (_terminationLabel(next) != null) {
      _recordResult(next);
      Haptics.heavy();
      Sounds.instance.play(Sfx.gameEnd);
    } else if (next.isCheck) {
      Haptics.heavy();
      Sounds.instance.play(Sfx.check);
    } else if (before.board.pieceAt(move.to) != null) {
      Haptics.medium();
      Sounds.instance.play(Sfx.capture);
    } else {
      Haptics.selection();
      Sounds.instance.play(Sfx.move);
    }
  }

  void _takeback() {
    if (_history.isEmpty) return;
    setState(() {
      final last = _history.removeLast();
      _position = last.before;
      if (_autoFlip) _orientation = last.before.turn;
    });
  }

  Future<void> _copyPgn() async {
    final pgn = exportPgn(
      sanMoves: [for (final ply in _history) ply.san],
      result: pgnResult(_position),
      playedOn: DateTime.now(),
    );
    await Clipboard.setData(ClipboardData(text: pgn));
    if (!mounted) return;
    ScaffoldMessenger.of(context)
        .showSnackBar(const SnackBar(content: Text('PGN copied')));
  }

  void _review() {
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => AnalysisPage(
          positions: [for (final ply in _history) ply.before, _position],
          moves: [for (final ply in _history) ply.move],
          sans: [for (final ply in _history) ply.san],
          orientation: _orientation,
          gameId: _recordedGameId,
        ),
      ),
    );
  }

  void _newGame() {
    setState(() {
      _position = Chess.initial;
      _history.clear();
      _orientation = Side.white;
    });
    _coach?.reset();
  }

  /// Null while the game is live. Mirrors the server's precedence:
  /// checkmate and stalemate before insufficient material.
  /// Files the finished game.
  ///
  /// Hot-seat games were recorded nowhere at all: two people play a game on
  /// one phone and it left no trace, which is a strange thing for a game to do.
  /// Recorded from White's point of view, since there is no "you" here — both
  /// players are sitting at the same device.
  /// The id this game was filed under, once it has been.
  String? _recordedGameId;

  void _recordResult(Position finished) {
    if (_history.isEmpty) return;
    final outcome = finished.isCheckmate
        ? (finished.turn == Side.white ? 'loss' : 'win')
        : 'draw';
    final termination = finished.isCheckmate
        ? 'checkmate'
        : finished.isStalemate
            ? 'stalemate'
            : 'insufficient_material';
    final id = const Uuid().v4();
    _recordedGameId = id;
    unawaited(
      GameStore.instance.recordFinished(
        LocalGame(
          id: id,
          opponent: 'hot_seat',
          level: null,
          outcome: outcome,
          termination: termination,
          moves: [for (final ply in _history) ply.move.uci],
          playedWhite: true,
          playedAt: DateTime.now(),
        ),
      ),
    );
    unawaited(Telemetry.finishedGame(
      kind: 'hot_seat',
      outcome: outcome,
      termination: termination,
      plyCount: _history.length,
    ));
  }

  static String? _terminationLabel(Position p) {
    if (p.isCheckmate) {
      return '${p.turn == Side.white ? 'Black' : 'White'} wins by checkmate';
    }
    if (p.isStalemate) return 'Draw by stalemate';
    if (p.isInsufficientMaterial) return 'Draw — insufficient material';
    return null;
  }

  String get _statusLine {
    final over = _terminationLabel(_position);
    if (over != null) return over;
    final mover = _position.turn == Side.white ? 'White' : 'Black';
    return _position.isCheck ? '$mover to move — check' : '$mover to move';
  }

  @override
  Widget build(BuildContext context) {
    _syncEval();
    _syncCoach();
    final theme = Theme.of(context);
    final over = _isOver;

    return Scaffold(
      appBar: AppBar(
        title: const Text('Hot seat'),
        actions: [
          IconButton(
            tooltip: _coaching ? 'Coach off' : 'Coach on',
            isSelected: _coaching,
            icon: const Icon(Icons.school_outlined),
            selectedIcon: const Icon(Icons.school),
            onPressed: _toggleCoach,
          ),
          IconButton(
            tooltip: _showThreats ? 'Hide threats' : 'Show threats',
            isSelected: _showThreats,
            icon: const Icon(Icons.warning_amber_outlined),
            onPressed: () => setState(() => _showThreats = !_showThreats),
          ),
          IconButton(
            tooltip: _autoFlip ? 'Auto-flip on' : 'Auto-flip off',
            isSelected: _autoFlip,
            icon: const Icon(Icons.sync_alt),
            selectedIcon: const Icon(Icons.sync_alt, weight: 700),
            onPressed: () => setState(() {
              _autoFlip = !_autoFlip;
              if (_autoFlip) _orientation = _position.turn;
            }),
          ),
          IconButton(
            tooltip: 'Copy PGN',
            icon: const Icon(Icons.content_copy),
            onPressed: _history.isEmpty ? null : _copyPgn,
          ),
          IconButton(
            tooltip: 'Flip board',
            icon: const Icon(Icons.screen_rotation_alt),
            onPressed: () => setState(() {
              _orientation = _orientation == Side.white
                  ? Side.black
                  : Side.white;
            }),
          ),
        ],
      ),
      body: SafeArea(
        child: Column(
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 12),
              child: Row(
                children: [
                  Icon(
                    over ? Icons.flag_outlined : Icons.circle,
                    size: over ? 20 : 12,
                    color: over
                        ? theme.colorScheme.primary
                        : (_position.turn == Side.white
                              ? theme.colorScheme.onSurface
                              : theme.colorScheme.onSurfaceVariant),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Text(
                      _statusLine,
                      style: theme.textTheme.titleMedium?.copyWith(
                        fontWeight: over ? FontWeight.w700 : FontWeight.w500,
                      ),
                    ),
                  ),
                  Text(
                    '${_history.length} ply',
                    style: theme.textTheme.labelMedium?.copyWith(
                      color: theme.colorScheme.onSurfaceVariant,
                    ),
                  ),
                ],
              ),
            ),
            if (_coach case final coach?) CoachPanel(coach: coach),
            // The stage keeps the board square and central; on a short or
            // landscape window an unbounded square board overflows the column.
            Expanded(
              child: GameStage(
                sans: [for (final ply in _history) ply.san],
                previewPly: _previewPly,
                onSeek: (ply) => setState(() => _previewPly = ply),
                evalBar: _eval == null
                    ? null
                    : ListenableBuilder(
                        listenable: _eval!,
                        builder: (context, _) => EvalBar(
                          eval: _eval!.eval,
                          orientation: _orientation,
                        ),
                      ),
                board: ChessBoard(
                  position: _shownPosition,
                  orientation: _orientation,
                  lastMove: _shownLastMove,
                  interactive: !over && _previewPly == null,
                  reveal: _reveal,
                  showThreats: _showThreats && _previewPly == null,
                  palette: Settings.instance.palette,
                  onMove: _onMove,
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 16),
              child: Row(
                spacing: 12,
                children: [
                  Expanded(
                    child: OutlinedButton.icon(
                      onPressed: _history.isEmpty ? null : _takeback,
                      icon: const Icon(Icons.undo),
                      label: const Text('Takeback'),
                    ),
                  ),
                  Expanded(
                    child: over
                        ? FilledButton.icon(
                            onPressed:
                                _history.isEmpty || !_flag(Feature.analysis)
                                    ? null
                                    : _review,
                            icon: const Icon(Icons.insights_outlined),
                            label: const Text('Review'),
                          )
                        : FilledButton.icon(
                            onPressed: _history.isEmpty ? null : _newGame,
                            icon: const Icon(Icons.restart_alt),
                            label: const Text('New game'),
                          ),
                  ),
                  if (over)
                    Expanded(
                      child: OutlinedButton.icon(
                        onPressed: () => goHome(context),
                        icon: const Icon(Icons.home_outlined, size: 18),
                        label: const Text('Home'),
                      ),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

