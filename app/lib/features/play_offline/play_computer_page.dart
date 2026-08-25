import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../core/settings.dart';
import '../../core/sound.dart';
import '../analysis/analysis_page.dart';
import '../board/chess_board.dart';
import '../engine/difficulty.dart';
import '../engine/engine_adapter.dart';
import '../engine/engine_provider.dart';
import 'pgn_export.dart';

class PlayComputerPage extends StatefulWidget {
  const PlayComputerPage({
    super.key,
    required this.level,
    required this.playerSide,
    this.engine,
    this.humanLikePacing = true,
  });

  final DifficultyLevel level;
  final Side playerSide;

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

  /// Bumped whenever the game is reset or abandoned, so a move arriving from a
  /// search we no longer care about is dropped instead of played onto a board
  /// that has moved on.
  int _generation = 0;

  bool get _playerToMove => _position.turn == widget.playerSide;
  bool get _isOver => _resigned || _terminationLabel(_position) != null;

  @override
  void initState() {
    super.initState();
    if (!_playerToMove) _letComputerMove();
  }

  @override
  void dispose() {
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

  void _apply(NormalMove move) {
    final before = _position;
    final (next, san) = before.makeSan(move);
    setState(() {
      _position = next;
      _history.add((before: before, move: move, san: san));
      _hint = null; // a hint is about one position only
    });

    // Sound and haptics carry the same three-way distinction, so the game is
    // legible with either one switched off.
    if (_terminationLabel(next) != null) {
      HapticFeedback.heavyImpact();
      Sounds.instance.play(Sfx.gameEnd);
    } else if (next.isCheck) {
      HapticFeedback.heavyImpact();
      Sounds.instance.play(Sfx.check);
    } else if (before.board.pieceAt(move.to) != null) {
      HapticFeedback.mediumImpact();
      Sounds.instance.play(Sfx.capture);
    } else {
      HapticFeedback.selectionClick();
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
    setState(() {
      _generation++;
      _position = Chess.initial;
      _history.clear();
      _thinking = false;
      _resigned = false;
      _hint = null;
      _hintsUsed = 0;
    });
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
          playedOn: DateTime.now(),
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
    if (_resigned) return 'You resigned';
    final over = _terminationLabel(_position);
    if (over != null) return over;
    if (_thinking) return '${widget.level.name} is thinking…';
    return _position.isCheck
        ? (_playerToMove ? 'Your move — check' : 'Check')
        : (_playerToMove ? 'Your move' : 'Waiting…');
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Scaffold(
      appBar: AppBar(
        title: Text('Level ${widget.level.level} · ${widget.level.name}'),
        actions: [
          IconButton(
            tooltip: _showThreats ? 'Hide threats' : 'Show threats',
            isSelected: _showThreats,
            icon: const Icon(Icons.warning_amber_outlined),
            onPressed: () => setState(() => _showThreats = !_showThreats),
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
                      _statusLine,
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
            Expanded(
              flex: 5,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 8),
                child: Center(
                  child: AspectRatio(
                    aspectRatio: 1,
                    child: ChessBoard(
                      position: _position,
                      orientation: widget.playerSide,
                      lastMove: _history.isEmpty ? null : _history.last.move,
                      interactive: _playerToMove && !_thinking && !_isOver,
                      hint: _hint,
                      showThreats: _showThreats,
                      palette: Settings.instance.palette,
                      onMove: _onPlayerMove,
                    ),
                  ),
                ),
              ),
            ),
            const SizedBox(height: 10),
            Expanded(flex: 2, child: _MoveStrip(history: _history)),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 4, 16, 16),
              child: _isOver
                  ? Row(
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
                                : () => setState(() => _resigned = true),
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

class _MoveStrip extends StatelessWidget {
  const _MoveStrip({required this.history});

  final List<({Position before, NormalMove move, String san})> history;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    if (history.isEmpty) {
      return Center(
        child: Text(
          'Drag a piece, or tap it and tap where it goes.',
          style: theme.textTheme.bodySmall?.copyWith(
            color: theme.colorScheme.onSurfaceVariant,
          ),
        ),
      );
    }
    final rows = <Widget>[];
    for (var i = 0; i < history.length; i += 2) {
      rows.add(
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
          child: Row(
            children: [
              SizedBox(
                width: 34,
                child: Text(
                  '${(i ~/ 2) + 1}.',
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ),
              SizedBox(width: 64, child: Text(history[i].san)),
              SizedBox(
                width: 64,
                child: Text(i + 1 < history.length ? history[i + 1].san : ''),
              ),
            ],
          ),
        ),
      );
    }
    return ListView(
      padding: const EdgeInsets.symmetric(horizontal: 10),
      children: rows,
    );
  }
}
