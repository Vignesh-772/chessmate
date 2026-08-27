import 'package:flutter/material.dart';

/// The board, with the game's moves in a panel above it.
///
/// The move list has been under the board, beside it, and over its top-left
/// corner. Over the board it was never quite right: even display-only and half
/// transparent, a panel sitting on a8 is a panel sitting on part of the game,
/// and it made the corner harder to read exactly when a rook or a queen was
/// working there. Above the board it costs a strip of empty screen instead,
/// which is the cheapest thing on the page.
///
/// Still translucent and still square, so it reads as the same object it was.
class GameStage extends StatelessWidget {
  const GameStage({
    super.key,
    required this.board,
    required this.sans,
    required this.previewPly,
    required this.onSeek,
  });

  /// The configured board. The stage does not know about chess.
  final Widget board;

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
        if (sans.isNotEmpty)
          Align(
            alignment: Alignment.centerLeft,
            child: Padding(
              padding: const EdgeInsets.fromLTRB(16, 2, 16, 6),
              // Display only: it says where you are, the controls under the
              // board do the steering. Left-aligned so it sits over the same
              // corner it used to, without being on it.
              child: IgnorePointer(
                child: _MoveOverlay(sans: sans, previewPly: previewPly),
              ),
            ),
          ),
        Expanded(
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8),
            child: Center(
              child: AspectRatio(aspectRatio: 1, child: board),
            ),
          ),
        ),
        if (sans.isNotEmpty)
          _MoveControls(sans: sans, previewPly: previewPly, onSeek: onSeek),
      ],
    );
  }
}

/// Step back and forward, under the board.
class _MoveControls extends StatelessWidget {
  const _MoveControls({
    required this.sans,
    required this.previewPly,
    required this.onSeek,
  });

  final List<String> sans;
  final int? previewPly;
  final ValueChanged<int?> onSeek;

  int get _cursor => previewPly ?? sans.length - 1;

  void _step(int by) {
    final next = (_cursor + by).clamp(0, sans.length - 1);
    // Stepping forward onto the last move means catching up with the game,
    // which is "back to live" rather than a preview of the present.
    onSeek(next == sans.length - 1 ? null : next);
  }

  Future<void> _openFullList(BuildContext context) async {
    final chosen = await Navigator.of(context).push<int>(
      MaterialPageRoute<int>(
        builder: (_) => MoveListPage(sans: sans, selected: previewPly),
      ),
    );
    if (chosen != null) onSeek(chosen);
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final previewing = previewPly != null;
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 6, 12, 2),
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
              onPressed: () => onSeek(null),
              child: const Text('Live'),
            ),
          IconButton(
            tooltip: 'All moves',
            onPressed: () => _openFullList(context),
            icon: const Icon(Icons.list_alt, size: 20),
          ),
        ],
      ),
    );
  }
}

/// The translucent square in the corner. Shows where you are; does not steer.
class _MoveOverlay extends StatelessWidget {
  const _MoveOverlay({required this.sans, required this.previewPly});

  final List<String> sans;
  final int? previewPly;

  @override
  Widget build(BuildContext context) {
    final cursor = previewPly ?? sans.length - 1;
    final moveNumber = (cursor ~/ 2) + 1;
    final byWhite = cursor.isEven;
    final previewing = previewPly != null;

    return SizedBox(
      width: 104,
      child: DecoratedBox(
        // Half-transparent still, so it stays the quiet thing it was rather
        // than becoming a card competing with the board.
        decoration: BoxDecoration(
          color: Theme.of(context).colorScheme.onSurface.withValues(alpha: 0.08),
          borderRadius: BorderRadius.circular(10),
          border: Border.all(
            color: Theme.of(context).colorScheme.outlineVariant,
          ),
        ),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(8, 6, 8, 6),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Text(
                    '${cursor + 1}/${sans.length}',
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.onSurfaceVariant,
                      fontSize: 9.5,
                      fontWeight: FontWeight.w700,
                      letterSpacing: 0.4,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 2),
              Text(
                '$moveNumber${byWhite ? '.' : '…'} ${sans[cursor]}',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  color: previewing
                      ? Theme.of(context).colorScheme.primary
                      : Theme.of(context).colorScheme.onSurface,
                  fontSize: 16,
                  fontWeight: FontWeight.w700,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            ],
          ),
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
