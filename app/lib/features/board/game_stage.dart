import 'package:flutter/material.dart';

/// The board, with the game's moves floating over its top-left corner.
///
/// The move list has been under the board and beside it. Under, it cost a
/// third of a phone screen to show four moves; beside, it took width off the
/// board on every screen even when nobody was reading it. Over the corner it
/// costs nothing until you look at it — and the top-left corner of a chess
/// board is the emptiest part of it for most of a game, because that is where
/// the pieces have left.
///
/// The panel is deliberately translucent. Squares underneath stay legible, so
/// it never hides something you needed to see.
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
        Expanded(
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8),
            child: Center(
              child: AspectRatio(
                aspectRatio: 1,
                child: Stack(
                  children: [
                    Positioned.fill(child: board),
                    if (sans.isNotEmpty)
                      // Display only. The panel sits over the corner of a
                      // board somebody is playing on, so it must not take
                      // pointers: with it hit-testable, a8, b8, a7 and b7 were
                      // untappable and a rook could not leave the corner.
                      // The controls live under the board instead, where they
                      // cannot cover a square.
                      Positioned(
                        top: 8,
                        left: 8,
                        child: IgnorePointer(
                          child: _MoveOverlay(
                            sans: sans,
                            previewPly: previewPly,
                          ),
                        ),
                      ),
                  ],
                ),
              ),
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
        // Half-transparent on purpose: the squares underneath stay readable,
        // so the panel can never be hiding the thing you were looking for.
        decoration: BoxDecoration(
          color: Colors.black.withValues(alpha: 0.5),
          borderRadius: BorderRadius.circular(10),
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
                    style: const TextStyle(
                      color: Colors.white70,
                      fontSize: 9.5,
                      fontWeight: FontWeight.w700,
                      letterSpacing: 0.4,
                      fontFeatures: [FontFeature.tabularFigures()],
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
                  color: previewing ? const Color(0xFFE8C766) : Colors.white,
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
