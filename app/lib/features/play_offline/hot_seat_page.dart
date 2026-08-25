import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../core/settings.dart';
import '../../core/sound.dart';
import '../analysis/analysis_page.dart';
import '../board/chess_board.dart';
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
  const HotSeatPage({super.key});

  @override
  State<HotSeatPage> createState() => _HotSeatPageState();
}

class _HotSeatPageState extends State<HotSeatPage> {
  Position _position = Chess.initial;
  final List<_Ply> _history = [];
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

    // Distinct feedback per event: a capture should not feel like a quiet move,
    // and check should not feel like either.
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
  }

  /// Null while the game is live. Mirrors the server's precedence:
  /// checkmate and stalemate before insufficient material.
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
    final theme = Theme.of(context);
    final over = _isOver;

    return Scaffold(
      appBar: AppBar(
        title: const Text('Hot seat'),
        actions: [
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
            // Expanded + AspectRatio rather than letting the board take the
            // full width: on a short or landscape window an unbounded square
            // board overflows the column.
            Expanded(
              flex: 5,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 8),
                child: Center(
                  child: AspectRatio(
                    aspectRatio: 1,
                    child: ChessBoard(
                      position: _position,
                      orientation: _orientation,
                      lastMove: _history.isEmpty ? null : _history.last.move,
                      interactive: !over,
                      showThreats: _showThreats,
                      palette: Settings.instance.palette,
                      onMove: _onMove,
                    ),
                  ),
                ),
              ),
            ),
            const SizedBox(height: 12),
            Expanded(flex: 2, child: _MoveList(history: _history)),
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
                            onPressed: _history.isEmpty ? null : _review,
                            icon: const Icon(Icons.insights_outlined),
                            label: const Text('Review'),
                          )
                        : FilledButton.icon(
                            onPressed: _history.isEmpty ? null : _newGame,
                            icon: const Icon(Icons.restart_alt),
                            label: const Text('New game'),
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

class _MoveList extends StatelessWidget {
  const _MoveList({required this.history});

  final List<_Ply> history;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    if (history.isEmpty) {
      return Center(
        child: Text(
          'Drag a piece, or tap it and tap where it goes.',
          style: theme.textTheme.bodyMedium?.copyWith(
            color: theme.colorScheme.onSurfaceVariant,
          ),
        ),
      );
    }

    final rows = <Widget>[];
    for (var i = 0; i < history.length; i += 2) {
      final number = (i ~/ 2) + 1;
      final white = history[i].san;
      final black = i + 1 < history.length ? history[i + 1].san : '';
      rows.add(
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
          child: Row(
            children: [
              SizedBox(
                width: 34,
                child: Text(
                  '$number.',
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ),
              SizedBox(width: 64, child: Text(white)),
              SizedBox(width: 64, child: Text(black)),
            ],
          ),
        ),
      );
    }

    return ListView(
      padding: const EdgeInsets.symmetric(horizontal: 10),
      reverse: false,
      children: rows,
    );
  }
}
