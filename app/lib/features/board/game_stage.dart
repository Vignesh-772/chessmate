import 'dart:math' as math;

import 'package:flutter/material.dart';

/// The board, with the game's moves as a strip beneath it.
///
/// The move list has been under the board, beside it, over its top-left
/// corner, and in a panel above it. Each was wrong for its own reason: under
/// it as a list it cost a third of the screen to show four moves; beside it,
/// width on every screen even when nobody was reading; over the corner, it sat
/// on part of the game; in a panel, it showed one move and told you nothing
/// about where that was.
///
/// A horizontal strip is the answer to all four. It costs one row, shows the
/// shape of the game, and can be scrubbed straight to a move instead of
/// stepping back eleven times.
class GameStage extends StatelessWidget {
  const GameStage({
    super.key,
    required this.board,
    required this.sans,
    required this.previewPly,
    required this.onSeek,
    this.evalBar,
  });

  /// The configured board. The stage does not know about chess.
  final Widget board;

  /// Drawn down the left of the board, the same height as it. Null leaves the
  /// board exactly where it was, so a screen that does not want one pays
  /// nothing for the option.
  final Widget? evalBar;

  /// The lane the bar occupies, and the gap between it and the board. Fixed
  /// rather than measured so the board is the same size whether or not the bar
  /// is drawn — a board that resizes when you toggle a setting is worse than
  /// either layout.
  static const barWidth = 10.0;
  static const _gap = 8.0;

  /// Moves in SAN, in order.
  final List<String> sans;

  /// Null while following the live game; otherwise the ply being shown.
  final int? previewPly;

  /// Called with a ply to look at, or null to return to the live position.
  final ValueChanged<int?> onSeek;

  @override
  Widget build(BuildContext context) {
    return Column(
      children: [
        Expanded(
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8),
            child: LayoutBuilder(
              builder: (context, constraints) {
                // The board is square, so its side is whichever of the two
                // dimensions runs out first once the bar's lane is taken off.
                final lane = evalBar == null ? 0.0 : barWidth + _gap;
                final side = math.min(
                  constraints.maxWidth - lane,
                  constraints.maxHeight,
                );
                return Center(
                  child: SizedBox(
                    height: side,
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        if (evalBar case final bar?) ...[
                          SizedBox(width: barWidth, height: side, child: bar),
                          const SizedBox(width: _gap),
                        ],
                        SizedBox(width: side, height: side, child: board),
                      ],
                    ),
                  ),
                );
              },
            ),
          ),
        ),
        if (sans.isNotEmpty)
          _MoveControls(sans: sans, previewPly: previewPly, onSeek: onSeek),
      ],
    );
  }
}

/// The game as a strip you can scrub, with the stepper under it.
///
/// A timeline rather than a single move: one move at a time told you where you
/// were and nothing about where that was in the game. A strip shows the shape
/// of it — how far in you are, what came just before — and can be tapped
/// directly, which is faster than stepping back eleven times.
class _MoveControls extends StatefulWidget {
  const _MoveControls({
    required this.sans,
    required this.previewPly,
    required this.onSeek,
  });

  final List<String> sans;
  final int? previewPly;
  final ValueChanged<int?> onSeek;

  @override
  State<_MoveControls> createState() => _MoveControlsState();
}

class _MoveControlsState extends State<_MoveControls> {
  final _scroll = ScrollController();

  /// Every cell the same width, so the strip reads as evenly spaced ticks and
  /// so scrolling to one is arithmetic rather than a search through the tree.
  static const _cellWidth = 58.0;
  static const _cellGap = 4.0;
  static const _stride = _cellWidth + _cellGap;

  int get _cursor => widget.previewPly ?? widget.sans.length - 1;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) => _reveal(jump: true));
  }

  @override
  void didUpdateWidget(_MoveControls old) {
    super.didUpdateWidget(old);
    if (widget.sans.length != old.sans.length ||
        widget.previewPly != old.previewPly) {
      _reveal();
    }
  }

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  /// Keeps the focused move on screen.
  ///
  /// Centred rather than merely visible, so the moves either side of it are
  /// there too — the point of a timeline is the context, not the one cell.
  void _reveal({bool jump = false}) {
    if (!_scroll.hasClients || widget.sans.isEmpty) return;
    final viewport = _scroll.position.viewportDimension;
    final target = (_cursor * _stride) - (viewport / 2) + (_cellWidth / 2);
    final clamped = target.clamp(0.0, _scroll.position.maxScrollExtent);
    if (jump) {
      _scroll.jumpTo(clamped);
    } else {
      _scroll.animateTo(
        clamped,
        duration: const Duration(milliseconds: 220),
        curve: Curves.easeOut,
      );
    }
  }

  void _step(int by) {
    final next = (_cursor + by).clamp(0, widget.sans.length - 1);
    // Stepping forward onto the last move means catching up with the game,
    // which is being live rather than previewing the present.
    widget.onSeek(next == widget.sans.length - 1 ? null : next);
  }

  void _tap(int ply) =>
      widget.onSeek(ply == widget.sans.length - 1 ? null : ply);

  Future<void> _openFullList() async {
    final chosen = await Navigator.of(context).push<int>(
      MaterialPageRoute<int>(
        builder: (_) => MoveListPage(
          sans: widget.sans,
          selected: widget.previewPly,
        ),
      ),
    );
    if (chosen != null) _tap(chosen);
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final previewing = widget.previewPly != null;

    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        SizedBox(
          height: 44,
          child: ListView.builder(
            controller: _scroll,
            scrollDirection: Axis.horizontal,
            padding: const EdgeInsets.symmetric(horizontal: 12),
            itemCount: widget.sans.length,
            itemExtent: _stride,
            itemBuilder: (context, ply) => Padding(
              padding: const EdgeInsets.only(right: _cellGap),
              child: _MoveCell(
                san: widget.sans[ply],
                // Move numbers on White's ply only, the way they are written.
                number: ply.isEven ? (ply ~/ 2) + 1 : null,
                focused: ply == _cursor,
                // Everything after the focused move is still to come from the
                // reader's point of view, and dimming it is what makes the
                // strip read as a position in the game rather than a list.
                ahead: ply > _cursor,
                onTap: () => _tap(ply),
              ),
            ),
          ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(12, 0, 12, 2),
          child: Row(
            children: [
              IconButton(
                tooltip: 'Previous move',
                onPressed: _cursor > 0 ? () => _step(-1) : null,
                icon: const Icon(Icons.chevron_left),
              ),
              IconButton(
                tooltip: 'Next move',
                onPressed: previewing ? () => _step(1) : null,
                icon: const Icon(Icons.chevron_right),
              ),
              const SizedBox(width: 4),
              Expanded(
                child: previewing
                    ? Text(
                        'Looking back — the game is still going',
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: theme.colorScheme.primary,
                        ),
                      )
                    : const SizedBox.shrink(),
              ),
              if (previewing)
                TextButton(
                  onPressed: () => widget.onSeek(null),
                  child: const Text('Live'),
                ),
              IconButton(
                tooltip: 'All moves',
                onPressed: _openFullList,
                icon: const Icon(Icons.list_alt, size: 20),
              ),
            ],
          ),
        ),
      ],
    );
  }
}

/// One move on the strip.
class _MoveCell extends StatelessWidget {
  const _MoveCell({
    required this.san,
    required this.number,
    required this.focused,
    required this.ahead,
    required this.onTap,
  });

  final String san;

  /// Set on White's ply only.
  final int? number;
  final bool focused;
  final bool ahead;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colour = focused
        ? theme.colorScheme.onPrimary
        : ahead
            ? theme.colorScheme.onSurfaceVariant.withValues(alpha: 0.45)
            : theme.colorScheme.onSurface;

    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(8),
      child: Container(
        width: _MoveControlsState._cellWidth,
        alignment: Alignment.center,
        decoration: BoxDecoration(
          color: focused ? theme.colorScheme.primary : null,
          borderRadius: BorderRadius.circular(8),
          border: Border.all(
            color: focused
                ? theme.colorScheme.primary
                : theme.colorScheme.outlineVariant,
          ),
        ),
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            SizedBox(
              height: 11,
              child: number == null
                  ? null
                  : Text(
                      '$number',
                      style: TextStyle(
                        fontSize: 8.5,
                        height: 1,
                        fontWeight: FontWeight.w700,
                        color: colour.withValues(alpha: 0.7),
                        fontFeatures: const [FontFeature.tabularFigures()],
                      ),
                    ),
            ),
            Text(
              san,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(
                fontSize: 13,
                height: 1.1,
                fontWeight: focused ? FontWeight.w800 : FontWeight.w600,
                color: colour,
              ),
            ),
          ],
        ),
      ),
    );
  }
}


/// The whole move list, for when the corner panel is too small to read.
class MoveListPage extends StatelessWidget {
  const MoveListPage({super.key, required this.sans, this.selected});

  final List<String> sans;

  /// The ply currently being previewed, if any.
  final int? selected;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Scaffold(
      appBar: AppBar(title: const Text('Moves')),
      body: SafeArea(
        child: sans.isEmpty
            ? const Center(child: Text('No moves yet.'))
            : ListView.builder(
                itemCount: (sans.length + 1) ~/ 2,
                itemBuilder: (context, row) {
                  Widget cell(int ply) {
                    if (ply >= sans.length) {
                      return const Expanded(child: SizedBox());
                    }
                    return Expanded(
                      child: InkWell(
                        // Popping with the ply lets the caller decide what
                        // "go to this move" means for its own game.
                        onTap: () => Navigator.of(context).pop(ply),
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            vertical: 10,
                            horizontal: 8,
                          ),
                          decoration: BoxDecoration(
                            color: selected == ply
                                ? theme.colorScheme.primary.withValues(
                                    alpha: 0.14,
                                  )
                                : null,
                            borderRadius: BorderRadius.circular(6),
                          ),
                          child: Text(
                            sans[ply],
                            style: theme.textTheme.bodyLarge?.copyWith(
                              fontWeight: selected == ply
                                  ? FontWeight.w700
                                  : FontWeight.w500,
                            ),
                          ),
                        ),
                      ),
                    );
                  }

                  return Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 16,
                      vertical: 1,
                    ),
                    child: Row(
                      children: [
                        SizedBox(
                          width: 34,
                          child: Text(
                            '${row + 1}.',
                            style: theme.textTheme.bodyMedium?.copyWith(
                              color: theme.colorScheme.onSurfaceVariant,
                              fontFeatures: const [
                                FontFeature.tabularFigures(),
                              ],
                            ),
                          ),
                        ),
                        cell(row * 2),
                        cell(row * 2 + 1),
                      ],
                    ),
                  );
                },
              ),
      ),
    );
  }
}
