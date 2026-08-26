import 'package:flutter/material.dart';

/// The board, centred, with the game's moves in a rail beside it.
///
/// The move list used to sit under the board, which cost the board a third of
/// the screen on a phone and still only showed four moves. A vertical rail
/// costs it about fifty logical pixels of width, shows twice as many moves, and
/// leaves the board square and central where the eye expects it.
///
/// Tapping a move in the rail steps the board back to that position. That is
/// the same gesture as scrubbing a video and needs no explaining, which is why
/// there is no button for it.
class GameStage extends StatefulWidget {
  const GameStage({
    super.key,
    required this.board,
    required this.sans,
    required this.previewPly,
    required this.onSeek,
    this.railTitle = 'Moves',
  });

  /// The configured board. The stage does not know about chess.
  final Widget board;

  /// Moves in SAN, in order.
  final List<String> sans;

  /// Null while following the live game; otherwise the ply being shown.
  final int? previewPly;

  /// Called with a ply to preview, or null to return to the live position.
  final ValueChanged<int?> onSeek;

  final String railTitle;

  @override
  State<GameStage> createState() => _GameStageState();
}

class _GameStageState extends State<GameStage> {
  final _railScroll = ScrollController();

  @override
  void didUpdateWidget(GameStage old) {
    super.didUpdateWidget(old);
    // Follow the game as it is played, but not while somebody is reading back
    // through it -- yanking the list away mid-scroll is the whole reason
    // auto-scrolling gets a bad name.
    if (widget.sans.length != old.sans.length && widget.previewPly == null) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _toEnd());
    }
  }

  void _toEnd() {
    if (!_railScroll.hasClients) return;
    _railScroll.animateTo(
      _railScroll.position.maxScrollExtent,
      duration: const Duration(milliseconds: 220),
      curve: Curves.easeOut,
    );
  }

  @override
  void dispose() {
    _railScroll.dispose();
    super.dispose();
  }

  Future<void> _openFullList() async {
    final chosen = await Navigator.of(context).push<int>(
      MaterialPageRoute<int>(
        builder: (_) => MoveListPage(
          sans: widget.sans,
          selected: widget.previewPly,
        ),
      ),
    );
    if (chosen != null) widget.onSeek(chosen);
  }

  @override
  Widget build(BuildContext context) {
    final previewing = widget.previewPly != null;
    return Column(
      children: [
        Expanded(
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Expanded(
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 8),
                  child: Center(
                    child: AspectRatio(aspectRatio: 1, child: widget.board),
                  ),
                ),
              ),
              SizedBox(
                width: 60,
                child: _Rail(
                  scroll: _railScroll,
                  sans: widget.sans,
                  selected: widget.previewPly,
                  title: widget.railTitle,
                  onTapMove: widget.onSeek,
                  onExpand: widget.sans.isEmpty ? null : _openFullList,
                ),
              ),
            ],
          ),
        ),
        if (previewing) _PreviewBar(onReturn: () => widget.onSeek(null)),
      ],
    );
  }
}

class _Rail extends StatelessWidget {
  const _Rail({
    required this.scroll,
    required this.sans,
    required this.selected,
    required this.title,
    required this.onTapMove,
    required this.onExpand,
  });

  final ScrollController scroll;
  final List<String> sans;
  final int? selected;
  final String title;
  final ValueChanged<int?> onTapMove;
  final VoidCallback? onExpand;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Column(
      children: [
        InkWell(
          onTap: onExpand,
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 6),
            child: Column(
              children: [
                Text(
                  title.toUpperCase(),
                  style: theme.textTheme.labelSmall?.copyWith(
                    fontSize: 8.5,
                    letterSpacing: 1.1,
                    fontWeight: FontWeight.w700,
                    color: theme.colorScheme.onSurfaceVariant,
                  ),
                ),
                if (onExpand != null)
                  Icon(
                    Icons.open_in_full,
                    size: 11,
                    color: theme.colorScheme.onSurfaceVariant,
                  ),
              ],
            ),
          ),
        ),
        Expanded(
          child: sans.isEmpty
              ? Center(
                  child: Text(
                    '—',
                    style: TextStyle(color: theme.colorScheme.outline),
                  ),
                )
              : ListView.builder(
                  controller: scroll,
                  padding: const EdgeInsets.only(bottom: 8),
                  itemCount: (sans.length + 1) ~/ 2,
                  itemBuilder: (context, row) => _RailRow(
                    number: row + 1,
                    white: sans[row * 2],
                    black: row * 2 + 1 < sans.length ? sans[row * 2 + 1] : null,
                    whiteSelected: selected == row * 2,
                    blackSelected: selected == row * 2 + 1,
                    onTapWhite: () => onTapMove(row * 2),
                    onTapBlack: () => onTapMove(row * 2 + 1),
                  ),
                ),
        ),
      ],
    );
  }
}

class _RailRow extends StatelessWidget {
  const _RailRow({
    required this.number,
    required this.white,
    required this.black,
    required this.whiteSelected,
    required this.blackSelected,
    required this.onTapWhite,
    required this.onTapBlack,
  });

  final int number;
  final String white;
  final String? black;
  final bool whiteSelected;
  final bool blackSelected;
  final VoidCallback onTapWhite;
  final VoidCallback onTapBlack;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);

    Widget cell(String san, bool selected, VoidCallback onTap) => InkWell(
          onTap: onTap,
          child: Container(
            width: double.infinity,
            padding: const EdgeInsets.symmetric(vertical: 2, horizontal: 3),
            decoration: BoxDecoration(
              color: selected
                  ? theme.colorScheme.primary.withValues(alpha: 0.18)
                  : null,
              borderRadius: BorderRadius.circular(3),
            ),
            child: Text(
              san,
              textAlign: TextAlign.center,
              maxLines: 1,
              overflow: TextOverflow.clip,
              style: theme.textTheme.bodySmall?.copyWith(
                fontSize: 11,
                fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
              ),
            ),
          ),
        );

    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 3, vertical: 1),
      child: Column(
        children: [
          Text(
            '$number',
            style: theme.textTheme.labelSmall?.copyWith(
              fontSize: 8.5,
              color: theme.colorScheme.outline,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
          cell(white, whiteSelected, onTapWhite),
          if (black != null) cell(black!, blackSelected, onTapBlack),
        ],
      ),
    );
  }
}

class _PreviewBar extends StatelessWidget {
  const _PreviewBar({required this.onReturn});
  final VoidCallback onReturn;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Material(
      color: theme.colorScheme.secondaryContainer,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(16, 8, 8, 8),
        child: Row(
          children: [
            Icon(
              Icons.history,
              size: 17,
              color: theme.colorScheme.onSecondaryContainer,
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Text(
                'Looking back. The game is still going.',
                style: theme.textTheme.bodySmall?.copyWith(
                  color: theme.colorScheme.onSecondaryContainer,
                ),
              ),
            ),
            TextButton(
              onPressed: onReturn,
              child: const Text('Back to live'),
            ),
          ],
        ),
      ),
    );
  }
}

/// The whole move list, for when the rail is too narrow to read.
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
                    if (ply >= sans.length) return const Expanded(child: SizedBox());
                    return Expanded(
                      child: InkWell(
                        // Popping with the ply is what lets the caller decide
                        // what "go to this move" means for its own game.
                        onTap: () => Navigator.of(context).pop(ply),
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            vertical: 10,
                            horizontal: 8,
                          ),
                          decoration: BoxDecoration(
                            color: selected == ply
                                ? theme.colorScheme.primary
                                    .withValues(alpha: 0.14)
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
                    padding:
                        const EdgeInsets.symmetric(horizontal: 16, vertical: 1),
                    child: Row(
                      children: [
                        SizedBox(
                          width: 34,
                          child: Text(
                            '${row + 1}.',
                            style: theme.textTheme.bodyMedium?.copyWith(
                              color: theme.colorScheme.onSurfaceVariant,
                              fontFeatures: const [FontFeature.tabularFigures()],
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
