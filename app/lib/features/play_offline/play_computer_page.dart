import 'dart:async';

import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../core/go_home.dart';
import '../../core/haptics.dart';
import '../../core/settings.dart';
import '../../core/sound.dart';
import '../analysis/analysis_page.dart';
import 'package:uuid/uuid.dart';

import '../../core/chess/clock.dart';
import '../../core/firebase/telemetry.dart';
import '../feedback/feedback_sheet.dart';
import '../feedback/report_sheet.dart';
import '../result/result_card.dart';
import '../result/result_sheet.dart';
import '../../core/storage/game_store.dart';
import '../board/chess_board.dart';
import '../board/game_stage.dart';
import '../engine/difficulty.dart';
import '../engine/engine_adapter.dart';
import '../engine/engine_provider.dart';
import '../../core/config/app_config.dart';
import '../../core/config/config_client.dart';
import '../engine/isolate_engine.dart';
import '../eval/eval_bar.dart';
import '../eval/eval_controller.dart';
import '../training/coach.dart';
import '../training/coach_panel.dart';
import 'pgn_export.dart';

class PlayComputerPage extends StatefulWidget {
  const PlayComputerPage({
    super.key,
    required this.level,
    required this.playerSide,
    this.engine,
    this.humanLikePacing = true,
    this.resumeMoves = const [],
    this.timeControl,
    this.now = DateTime.now,
    this.config,
    this.coach,
    this.coachEngine,
  });

  final DifficultyLevel level;
  final Side playerSide;

  /// Whether the game opens with the coach on. Null defers to the setting.
  final bool? coach;

  /// The engine behind the coach. Defaults to a background Dart search — its
  /// own, never the opponent's, for the reason in [Coach]. Tests inject one
  /// that answers at once.
  final EngineAdapter? coachEngine;

  /// The engine to play against. Defaults to whatever [EngineProvider] picks
  /// for this level — the native engine at the top of the ladder, the Dart
  /// search below it.
  ///
  /// This is the seam ADR 0006 exists for: the native engine will arrive here
  /// without this page changing, and tests inject an in-process engine so they
  /// are not waiting on isolate startup.
  final EngineAdapter? engine;

  /// Whether the computer pauses before replying.
  ///
  /// Instant replies destroy the illusion of an opponent, so this is on by
  /// default — but some players genuinely prefer a machine that answers at once,
  /// and tests do too.
  final bool humanLikePacing;

  /// Moves to replay before handing the board over, so a game that was left
  /// unfinished is picked up exactly where it stopped.
  final List<String> resumeMoves;

  /// `"5+3"`, or null for an untimed game. Offline clocks are a local
  /// convenience with nothing riding on them — no rating, no server — which is
  /// why pausing one is allowed and pausing an online game is not.
  final String? timeControl;

  /// Which features are on. Null means everything, which is what a test and a
  /// config outage both look like.
  final ConfigClient? config;

  /// Where the time comes from.
  ///
  /// Injected for the same reason `chess-core` never calls `Instant::now()`:
  /// a clock that reads the wall clock itself can only be tested by waiting.
  /// Worse here than on the server — `flutter_test` runs `pump(duration)` on a
  /// fake clock while `DateTime.now()` keeps returning real time, so a clock
  /// wired to the latter simply never appears to move in a test.
  final DateTime Function() now;

  @override
  State<PlayComputerPage> createState() => _PlayComputerPageState();
}

class _PlayComputerPageState extends State<PlayComputerPage> {
  late final EngineAdapter _engine =
      widget.engine ?? EngineProvider.forLevel(widget.level);
  late final ComputerPlayer _computer = ComputerPlayer(
    engine: _engine,
    level: widget.level,
  );

  Position _position = Chess.initial;
  final List<({Position before, NormalMove move, String san})> _history = [];
  bool _thinking = false;
  bool _resigned = false;

  /// A suggested move, shown as an arrow until the player moves.
  NormalMove? _hint;

  /// Budgeted so asking for help stays a decision rather than a habit. The
  /// number will come from config once that exists — see ADR 0006.
  static const _hintsPerGame = 3;
  int _hintsUsed = 0;

  bool _showThreats = Settings.instance.threatsByDefault;

  /// The coach, while it is switched on.
  ///
  /// Only ever the player's side is coached here: grading the computer's
  /// moves would grade the ladder.
  Coach? _coach;
  bool get _coaching => _coach != null;

  /// Null while following the game; otherwise the ply being looked back at.
  ///
  /// Only ever a view: the game underneath is untouched, so returning to live
  /// needs no undo.
  int? _previewPly;

  GameClock? _clock;
  Timer? _tick;

  /// Held so it can be cancelled: a pending timer that outlives the page is a
  /// leak, and flutter_test fails the test that leaves one behind — which is
  /// how this was found.
  Timer? _celebration;

  /// A paused game accepts no moves and the computer stops thinking.
  ///
  /// Offline only. There is no equivalent online, where the clock is the
  /// server's and the opponent is a person who did not agree to wait.
  bool _paused = false;

  /// Bumped whenever the game is reset or abandoned, so a move arriving from a
  /// search we no longer care about is dropped instead of played onto a board
  /// that has moved on.
  int _generation = 0;

  bool get _playerToMove => _position.turn == widget.playerSide;
  /// Whose flag fell, if anybody's.
  Side? _flagged;

  bool get _isOver =>
      _resigned || _flagged != null || _terminationLabel(_position) != null;
  bool get _previewing => _previewPly != null;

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

  void _seek(int? ply) => setState(() => _previewPly = ply);

  void _togglePause() {
    final resuming = _paused;
    setState(() {
      _paused = !_paused;
      if (!resuming) {
        // Bumping the generation abandons the search in flight, so a move that
        // was already being computed cannot land on a paused board.
        _generation++;
        _thinking = false;
        // Otherwise pausing is a way to think for free, or a way to come back
        // to a game you have already lost on time.
        _clock?.pause(widget.now());
      } else {
        _clock?.resume(widget.now());
      }
    });
    // Coming back therefore has to start a fresh search rather than wait for
    // one that will never be delivered.
    if (resuming && !_playerToMove && !_isOver) _letComputerMove();
  }

  @override
  void initState() {
    super.initState();
    // Offline the opponent is a machine already, so there is no fairness
    // question here — only whether the player wants it, and whether the
    // feature is switched on at all.
    if (Settings.instance.evalBar && _flag(Feature.evalBar)) {
      _eval = EvalController(engine: IsolateEngine());
    }
    final control = widget.timeControl;
    if (control != null) {
      _clock = GameClock.parse(control, startedAt: widget.now());
    }
    unawaited(Telemetry.startedGame(
      kind: 'computer',
      level: widget.level.level,
      timeControl: widget.timeControl,
      hasClock: widget.timeControl != null,
    ));
    if (widget.resumeMoves.isNotEmpty) _replay(widget.resumeMoves);
    if (widget.coach ?? Settings.instance.coachByDefault) _startCoach();
    if (_clock != null) {
      _tick = Timer.periodic(const Duration(milliseconds: 200), (_) {
        if (!mounted) return;
        _checkFlag();
        if (!_isOver && !_paused) setState(() {});
      });
    }
    if (!_playerToMove) _letComputerMove();
  }

  bool _flag(String name) => widget.config?.config.flag(name) ?? true;

  /// Its own engine, never `_engine`: that one is choosing the opponent's move,
  /// and at the top levels it is Stockfish, which is one per process (ADR
  /// 0007). Sharing it would make the opponent wait on the bar.
  EvalController? _eval;

  /// The position the bar was last asked about.
  String? _evaluatedFen;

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

  void _startCoach() {
    // The panel listens for itself; this is for the arrow, which the board
    // takes from this page's build.
    final (engine, limits) = EngineProvider.forCoach();
    _coach = Coach(
      engine: widget.coachEngine ?? engine,
      coached: {widget.playerSide},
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

  /// Points the coach at the live game. Driven from build for the same reason
  /// [_syncEval] is, and cheap for the same reason: the coach ignores a
  /// position it is already following. Moves themselves go through [_apply]
  /// so the coach can grade them; this catches everything else — a takeback,
  /// a new game, the coach being switched on mid-game.
  void _syncCoach() {
    final coach = _coach;
    if (coach == null) return;
    final position = _position;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) coach.follow(position);
    });
  }

  @override
  void dispose() {
    _eval?.dispose();
    _coach?.dispose();
    _tick?.cancel();
    _celebration?.cancel();
    _engine.dispose();
    super.dispose();
  }

  static String? _terminationLabel(Position p) {
    if (p.isCheckmate) {
      return '${p.turn == Side.white ? 'Black' : 'White'} wins by checkmate';
    }
    if (p.isStalemate) return 'Draw by stalemate';
    if (p.isInsufficientMaterial) return 'Draw — insufficient material';
    return null;
  }

  /// Rebuilds a game from its moves, silently.
  ///
  /// Not routed through [_apply]: replaying twenty moves through the sound and
  /// haptics path would announce the whole game at once.
  void _replay(List<String> uciMoves) {
    for (final uci in uciMoves) {
      final move = NormalMove.fromUci(uci);
      if (!_position.isLegal(move)) break;
      final before = _position;
      final (next, san) = before.makeSan(move);
      _position = next;
      _history.add((before: before, move: move, san: san));
    }
  }

  /// Writes the game down after every move, which is what makes killing the
  /// app mid-game survivable.
  void _persist() {
    if (_history.isEmpty) return;
    unawaited(
      GameStore.instance.saveInProgress(
        SavedGame(
          level: widget.level.level,
          playedWhite: widget.playerSide == Side.white,
          moves: [for (final ply in _history) ply.move.uci],
          savedAt: widget.now(),
        ),
      ),
    );
  }

  /// Files the finished game and stops offering to resume it.
  /// The id this game was filed under, once it has been.
  String? _recordedGameId;

  void _recordResult() {
    final label = _terminationLabel(_position);
    final outcome = _resigned
        ? 'loss'
        : label == null
            ? 'draw'
            : label.startsWith('Draw')
                ? 'draw'
                : (label.startsWith(
                        widget.playerSide == Side.white ? 'White' : 'Black')
                    ? 'win'
                    : 'loss');

    final termination = _flagged != null
        ? 'timeout'
        : _resigned
            ? 'resignation'
            : _position.isCheckmate
                ? 'checkmate'
                : _position.isStalemate
                    ? 'stalemate'
                    : 'insufficient_material';

    unawaited(Telemetry.finishedGame(
      kind: 'computer',
      outcome: outcome,
      termination: termination,
      plyCount: _history.length,
      level: widget.level.level,
    ));
    _celebrate(outcome, termination);
    // Kept so the review this game opens is filed against the same game the
    // history list shows, rather than against nothing.
    final id = const Uuid().v4();
    _recordedGameId = id;
    unawaited(
      GameStore.instance.recordFinished(
        LocalGame(
          id: id,
          opponent: 'computer',
          level: widget.level.level,
          outcome: outcome,
          termination: termination,
          moves: [for (final ply in _history) ply.move.uci],
          playedWhite: widget.playerSide == Side.white,
          playedAt: widget.now(),
        ),
      ),
    );
  }

  /// Ends the game when somebody's clock runs out.
  ///
  /// Checked on the display tick rather than only after a move, because the
  /// whole point of a clock is that it can end a game while nothing is
  /// happening.
  void _checkFlag() {
    final clock = _clock;
    if (clock == null || _isOver || _paused) return;
    final fallen = clock.flagged(widget.now());
    if (fallen == null) return;
    setState(() => _flagged = fallen);
    Sounds.instance.play(Sfx.gameEnd);
    Haptics.heavy();
    _recordResult();
  }

  /// Shows the result, once, a beat after the last move lands.
  ///
  /// The delay is deliberate: opening a sheet in the same frame as the move
  /// that ended the game means nobody sees the move.
  void _celebrate(String outcome, String termination) {
    _celebration?.cancel();
    _celebration = Timer(const Duration(milliseconds: 700), () {
      if (!mounted) return;
      ResultSheet.show(
        context,
        GameResult(
          verdict: switch (outcome) {
            'win' => Verdict.won,
            'loss' => Verdict.lost,
            _ => Verdict.drawn,
          },
          headline: switch (outcome) {
            'win' => 'You won',
            'loss' => 'You lost',
            _ => 'Draw',
          },
          detail: _statusLine,
          opponent: '${widget.level.name} · around ${widget.level.targetElo}',
          finalPosition: _position,
          orientation: widget.playerSide,
          moveCount: (_history.length + 1) ~/ 2,
        ),
        onReview:
            _history.isEmpty || !_flag(Feature.analysis) ? null : _review,
        onPlayAgain: _newGame,
        onHome: () => goHome(context),
      ).then((_) async {
        // After the result has been read and dismissed, never during a game
        // and never on top of it. The gate decides whether to ask at all.
        if (!mounted) return;
        await GameStore.instance.load();
        if (!mounted) return;
        await FeedbackSheet.maybeAsk(
          context,
          gamesPlayed: GameStore.instance.finished.length,
          justLost: outcome == 'loss',
        );
      });
    });
  }

  void _apply(NormalMove move) {
    final before = _position;
    final (next, san) = before.makeSan(move);
    _clock?.onMove(widget.now());
    setState(() {
      _position = next;
      _history.add((before: before, move: move, san: san));
      _hint = null; // a hint is about one position only
    });
    _coach?.played(
      ply: _history.length - 1,
      before: before,
      move: move,
      san: san,
      after: next,
    );

    if (_terminationLabel(next) == null) {
      _persist();
    } else {
      _recordResult();
    }

    // Sound and haptics carry the same three-way distinction, so the game is
    // legible with either one switched off.
    if (_terminationLabel(next) != null) {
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

  Future<void> _letComputerMove() async {
    if (_isOver) return;
    final generation = _generation;
    setState(() => _thinking = true);

    final move = await _computer.chooseMove(
      _position,
      pace: widget.humanLikePacing,
    );

    // The board may have been reset, or the page popped, while we were thinking.
    if (!mounted || generation != _generation) return;
    setState(() => _thinking = false);
    if (move == null) return;
    _apply(move);
  }

  void _onPlayerMove(NormalMove move) {
    if (!_playerToMove || _thinking || _isOver) return;
    _apply(move);
    if (!_isOver) _letComputerMove();
  }

  /// Undo back to the player's own turn — one ply if the computer has not
  /// replied yet, two if it has. Taking back only half a move would leave the
  /// computer on move and it would simply play again.
  void _takeback() {
    if (_history.isEmpty || _thinking) return;
    setState(() {
      _generation++;
      _resigned = false;
      // Restore to the position before the ply we removed — not to the `before`
      // of whatever is now last, which would undo one move too many and leave
      // the ply count disagreeing with the board.
      var restored = _history.removeLast();
      if (_history.isNotEmpty && restored.before.turn != widget.playerSide) {
        restored = _history.removeLast();
      }
      _position = restored.before;
    });
    if (!_playerToMove && !_isOver) _letComputerMove();
  }

  void _newGame() {
    final control = widget.timeControl;
    setState(() {
      _flagged = null;
      _clock = control == null
          ? null
          : GameClock.parse(control, startedAt: widget.now());
      _generation++;
      _position = Chess.initial;
      _history.clear();
      _thinking = false;
      _resigned = false;
      _hint = null;
      _hintsUsed = 0;
      _previewPly = null;
      _paused = false;
    });
    _coach?.reset();
    // The finished game has already been filed; there is nothing left to
    // resume, and offering to would restore a game that is over.
    unawaited(GameStore.instance.clearInProgress());
    if (!_playerToMove) _letComputerMove();
  }

  Future<void> _requestHint() async {
    if (_hintsUsed >= _hintsPerGame || _thinking || _isOver || !_playerToMove) {
      return;
    }
    final generation = _generation;
    setState(() => _thinking = true);
    final result = await _engine.search(
      _position,
      limits: const SearchLimits(
        depth: 6,
        moveTime: Duration(milliseconds: 700),
      ),
    );
    if (!mounted || generation != _generation) return;
    setState(() {
      _thinking = false;
      _hint = result.best?.move;
      if (_hint != null) _hintsUsed++;
    });
  }

  void _review() {
    // positions must be one longer than moves: every `before`, plus where the
    // game actually ended.
    final positions = [for (final ply in _history) ply.before, _position];
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => AnalysisPage(
          positions: positions,
          moves: [for (final ply in _history) ply.move],
          sans: [for (final ply in _history) ply.san],
          orientation: widget.playerSide,
          gameId: _recordedGameId,
        ),
      ),
    );
  }

  Future<void> _copyPgn() async {
    final playerIsWhite = widget.playerSide == Side.white;
    await Clipboard.setData(
      ClipboardData(
        text: exportPgn(
          sanMoves: [for (final p in _history) p.san],
          result: _resigned
              ? (playerIsWhite ? '0-1' : '1-0')
              : pgnResult(_position),
          playedOn: widget.now(),
          event: 'vs ${widget.level.name}',
          white: playerIsWhite ? 'Player' : 'ChessMate ${widget.level.name}',
          black: playerIsWhite ? 'ChessMate ${widget.level.name}' : 'Player',
        ),
      ),
    );
    if (!mounted) return;
    ScaffoldMessenger.of(context)
        .showSnackBar(const SnackBar(content: Text('PGN copied')));
  }

  String get _statusLine {
    if (_flagged != null) {
      return _flagged == widget.playerSide
          ? 'You lost on time'
          : '${widget.level.name} lost on time';
    }
    if (_resigned) return 'You resigned';
    final over = _terminationLabel(_position);
    if (over != null) return over;
    if (_thinking) return '${widget.level.name} is thinking…';
    return _position.isCheck
        ? (_playerToMove ? 'Your move — check' : 'Check')
        : (_playerToMove ? 'Your move' : 'Waiting…');
  }

  /// What the coach says was best last move, for the board's dashed arrow.
  NormalMove? get _reveal =>
      _previewing ? null : _coach?.revealFor(_position);

  @override
  Widget build(BuildContext context) {
    _syncEval();
    _syncCoach();
    final theme = Theme.of(context);
    return Scaffold(
      appBar: AppBar(
        title: Text('Level ${widget.level.level} · ${widget.level.name}'),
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
            tooltip: _paused ? 'Resume' : 'Pause',
            isSelected: _paused,
            icon: Icon(_paused ? Icons.play_arrow : Icons.pause),
            onPressed: _isOver ? null : _togglePause,
          ),
          IconButton(
            tooltip: 'Report a problem',
            icon: const Icon(Icons.flag_outlined),
            onPressed: () => ReportSheet.show(context, from: 'computer game'),
          ),
          IconButton(
            tooltip: 'Copy PGN',
            icon: const Icon(Icons.content_copy),
            onPressed: _history.isEmpty ? null : _copyPgn,
          ),
        ],
      ),
      body: SafeArea(
        child: Column(
          children: [
            SizedBox(
              height: 3,
              child: _thinking
                  ? const LinearProgressIndicator(minHeight: 3)
                  : const SizedBox.shrink(),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 10, 16, 10),
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      _paused ? 'Paused' : _statusLine,
                      style: theme.textTheme.titleMedium?.copyWith(
                        fontWeight: _isOver ? FontWeight.w700 : FontWeight.w500,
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
            if (_coach case final coach?)
              CoachPanel(coach: coach, nameOf: (_) => 'Your'),
            if (_clock case final clock?)
              _ClockRow(
                label: widget.level.name,
                left: clock.remaining(widget.playerSide.opposite, widget.now()),
                running: !_playerToMove && !_isOver && !_paused,
              ),
            Expanded(
              child: GameStage(
                sans: [for (final ply in _history) ply.san],
                previewPly: _previewPly,
                onSeek: _seek,
                evalBar: _eval == null
                    ? null
                    : ListenableBuilder(
                        listenable: _eval!,
                        builder: (context, _) => EvalBar(
                          eval: _eval!.eval,
                          orientation: widget.playerSide,
                        ),
                      ),
                board: ChessBoard(
                  position: _shownPosition,
                  orientation: widget.playerSide,
                  lastMove: _shownLastMove,
                  // A board being read back through, or a paused one, is a
                  // picture rather than a game.
                  interactive: _playerToMove &&
                      !_thinking &&
                      !_isOver &&
                      !_previewing &&
                      !_paused,
                  hint: _previewing ? null : _hint,
                  reveal: _reveal,
                  showThreats: _showThreats && !_previewing,
                  palette: Settings.instance.palette,
                  onMove: _onPlayerMove,
                ),
              ),
            ),
            if (_clock case final clock?)
              _ClockRow(
                label: 'You',
                left: clock.remaining(widget.playerSide, widget.now()),
                running: _playerToMove && !_isOver && !_paused,
              ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 4, 16, 16),
              child: _isOver
                  ? Column(
                      spacing: 8,
                      children: [
                        Row(
                          spacing: 10,
                          children: [
                            Expanded(
                              child: FilledButton.icon(
                                onPressed: _history.isEmpty ? null : _review,
                                icon: const Icon(Icons.insights_outlined),
                                label: const Text('Review game'),
                              ),
                            ),
                            Expanded(
                              child: OutlinedButton(
                                onPressed: _newGame,
                                child: const Text('New game'),
                              ),
                            ),
                          ],
                        ),
                        // Its own row: three labels across a phone did not
                        // fit, and leaving is a different kind of choice
                        // from the two above it.
                        SizedBox(
                          width: double.infinity,
                          child: OutlinedButton.icon(
                            onPressed: () => goHome(context),
                            icon: const Icon(Icons.home_outlined, size: 18),
                            label: const Text('Home'),
                          ),
                        ),
                      ],
                    )
                  : Row(
                      spacing: 10,
                      children: [
                        Expanded(
                          child: OutlinedButton(
                            onPressed: (_history.isEmpty || _thinking)
                                ? null
                                : _takeback,
                            child: const Text('Takeback'),
                          ),
                        ),
                        Expanded(
                          child: OutlinedButton.icon(
                            onPressed:
                                (_hintsUsed >= _hintsPerGame ||
                                    _thinking ||
                                    !_playerToMove)
                                ? null
                                : _requestHint,
                            icon: const Icon(Icons.lightbulb_outline, size: 18),
                            label: Text(
                              'Hint '
                              '(${_hintsPerGame - _hintsUsed})',
                            ),
                          ),
                        ),
                        Expanded(
                          child: OutlinedButton(
                            onPressed: _history.isEmpty
                                ? null
                                : () {
                                    setState(() => _resigned = true);
                                    _recordResult();
                                  },
                            child: const Text('Resign'),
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



/// One side's clock.
class _ClockRow extends StatelessWidget {
  const _ClockRow({
    required this.label,
    required this.left,
    required this.running,
  });

  final String label;
  final Duration left;

  /// Whose clock is actually counting down. Shown, because a clock that looks
  /// the same whether or not it is running is a clock you have to think about.
  final bool running;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    // Under ten seconds it stops being information and starts being a warning.
    final urgent = left.inSeconds < 10;
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 8),
      color: running
          ? theme.colorScheme.primary.withValues(alpha: 0.10)
          : Colors.transparent,
      child: Row(
        children: [
          Text(
            label,
            style: theme.textTheme.bodyMedium?.copyWith(
              color: theme.colorScheme.onSurfaceVariant,
            ),
          ),
          const Spacer(),
          Text(
            formatClock(left),
            style: theme.textTheme.titleLarge?.copyWith(
              fontWeight: running ? FontWeight.w800 : FontWeight.w500,
              color: urgent && running ? theme.colorScheme.error : null,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
        ],
      ),
    );
  }
}
