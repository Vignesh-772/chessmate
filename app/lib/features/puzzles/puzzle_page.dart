import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/settings.dart';
import '../../core/sound.dart';
import '../board/chess_board.dart';
import 'puzzle.dart';

/// Solve one position.
///
/// The player has to find the move on the board rather than pick from a list,
/// because recognising a move and finding one are different skills and only the
/// second transfers to a real game.
class PuzzlePage extends StatefulWidget {
  const PuzzlePage({super.key, required this.puzzles, this.title = 'Puzzle'});

  final List<Puzzle> puzzles;
  final String title;

  @override
  State<PuzzlePage> createState() => _PuzzlePageState();
}

enum _Outcome { unsolved, wrong, solved }

class _PuzzlePageState extends State<PuzzlePage> {
  int _index = 0;
  _Outcome _outcome = _Outcome.unsolved;
  bool _hintShown = false;

  /// Set once the player solves it, so the board shows the move that worked.
  NormalMove? _played;

  Puzzle get _puzzle => widget.puzzles[_index];

  void _onMove(NormalMove move) {
    if (_outcome == _Outcome.solved) return;
    final correct = move.uci == _puzzle.solution;
    setState(() {
      _outcome = correct ? _Outcome.solved : _Outcome.wrong;
      _played = correct ? move : null;
    });
    Sounds.instance.play(correct ? Sfx.gameEnd : Sfx.illegal);
  }

  void _next() {
    setState(() {
      _index = (_index + 1) % widget.puzzles.length;
      _outcome = _Outcome.unsolved;
      _hintShown = false;
      _played = null;
    });
  }

  void _reveal() {
    setState(() {
      _outcome = _Outcome.solved;
      _played = NormalMove.fromUci(_puzzle.solution);
    });
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final puzzle = _puzzle;
    final solved = _outcome == _Outcome.solved;
    final toMove = puzzle.sideToMove == Side.white ? 'White' : 'Black';

    // On success show the resulting position, so the point of the move is
    // visible rather than described.
    final shown = solved && _played != null
        ? puzzle.position.playUnchecked(_played!)
        : puzzle.position;

    return Scaffold(
      appBar: AppBar(
        title: Text(widget.title),
        actions: [
          if (widget.puzzles.length > 1)
            Padding(
              padding: const EdgeInsets.only(right: 16),
              child: Center(
                child: Text(
                  '${_index + 1} / ${widget.puzzles.length}',
                  style: theme.textTheme.labelLarge,
                ),
              ),
            ),
        ],
      ),
      body: SafeArea(
        child: Column(
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 10, 20, 8),
              child: Row(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          switch (_outcome) {
                            _Outcome.solved => 'Solved — ${puzzle.solutionSan}',
                            _Outcome.wrong => 'Not that one. Try again.',
                            _Outcome.unsolved => '$toMove to play and win',
                          },
                          style: theme.textTheme.titleMedium?.copyWith(
                            fontWeight: FontWeight.w600,
                            color: switch (_outcome) {
                              _Outcome.solved => const Color(0xFF1F8A5C),
                              _Outcome.wrong => const Color(0xFFC0392B),
                              _Outcome.unsolved => null,
                            },
                          ),
                        ),
                        Text(
                          _hintShown && !solved
                              ? (puzzle.hint ?? puzzle.theme)
                              : puzzle.theme,
                          style: theme.textTheme.bodySmall?.copyWith(
                            color: theme.colorScheme.onSurfaceVariant,
                          ),
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
            Expanded(
              flex: 5,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 10),
                child: Center(
                  child: AspectRatio(
                    aspectRatio: 1,
                    child: ChessBoard(
                      position: shown,
                      orientation: puzzle.sideToMove,
                      palette: Settings.instance.palette,
                      lastMove: solved ? _played : null,
                      interactive: !solved,
                      onMove: _onMove,
                    ),
                  ),
                ),
              ),
            ),
            const Spacer(),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 16),
              child: Row(
                spacing: 10,
                children: [
                  if (!solved) ...[
                    Expanded(
                      child: OutlinedButton(
                        onPressed: _hintShown
                            ? null
                            : () => setState(() => _hintShown = true),
                        child: const Text('Hint'),
                      ),
                    ),
                    Expanded(
                      child: OutlinedButton(
                        onPressed: _reveal,
                        child: const Text('Show me'),
                      ),
                    ),
                  ],
                  if (solved)
                    Expanded(
                      child: FilledButton(
                        onPressed: widget.puzzles.length > 1
                            ? _next
                            : () => Navigator.of(context).pop(),
                        child: Text(
                          widget.puzzles.length > 1 ? 'Next' : 'Done',
                        ),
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
