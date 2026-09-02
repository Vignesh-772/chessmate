import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/chess/moves.dart';
import '../../core/config/app_config.dart';
import '../../core/config/config_client.dart';
import '../analysis/analysis_page.dart';
import '../home/home_style.dart';
import '../record/record_page.dart';
import 'history.dart';

/// Every game, online and offline, newest first.
class HistoryPage extends StatefulWidget {
  const HistoryPage({super.key, this.client, this.config});

  /// The server's copy. Null when there is no account — this screen still has
  /// the games played on this device, which is the only history somebody who
  /// has never signed in has.
  final HistoryClient? client;

  /// Which features are on. Null means everything, which is what a test and a
  /// config outage both look like.
  final ConfigClient? config;

  @override
  State<HistoryPage> createState() => _HistoryPageState();
}

class _HistoryPageState extends State<HistoryPage> {
  /// Which kinds to show. All of them by default: somebody opening their games
  /// wants their games, not a filtering exercise.
  final Set<String> _showing = {'online', 'computer', 'hot_seat'};

  List<HistoryEntry>? _games;
  bool _loaded = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  bool _flag(String name) => widget.config?.config.flag(name) ?? true;

  Future<void> _load() async {
    final games = await allGames(client: widget.client);
    if (!mounted) return;
    setState(() {
      _games = games;
      _loaded = true;
    });
  }

  List<HistoryEntry> get _visible =>
      [for (final g in _games ?? const <HistoryEntry>[]) if (_showing.contains(g.kind)) g];

  void _toggle(String kind) {
    setState(() {
      // Never leave every filter off: an empty screen that somebody caused by
      // tapping two chips reads as a bug.
      if (_showing.contains(kind) && _showing.length > 1) {
        _showing.remove(kind);
      } else {
        _showing.add(kind);
      }
    });
  }

  /// Opens a finished game in the review screen.
  Future<void> _review(HistoryEntry game) async {
    if (game.moves.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('That game has no moves to review.')),
      );
      return;
    }
    final replayed = replayUci(game.moves);
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => AnalysisPage(
          positions: replayed.positions,
          moves: replayed.moves,
          sans: replayed.sans,
          orientation: game.playedWhite ? Side.white : Side.black,
          gameId: game.id,
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) => Scaffold(
        backgroundColor: ground,
        appBar: AppBar(
          backgroundColor: ground,
          foregroundColor: buff,
          elevation: 0,
          title: const Text('Your games'),
          actions: [
            IconButton(
              tooltip: 'Your record',
              icon: const Icon(Icons.insights_outlined),
              onPressed: () => Navigator.of(context).push(
                MaterialPageRoute<void>(
                  builder: (_) => RecordPage(client: widget.client),
                ),
              ),
            ),
          ],
        ),
        body: SafeArea(
          top: false,
          child: Column(
            children: [
              SizedBox(
                height: 52,
                child: ListView(
                  scrollDirection: Axis.horizontal,
                  padding: const EdgeInsets.symmetric(horizontal: 16),
                  children: [
                    for (final kind in const [
                      ('online', 'Online'),
                      ('computer', 'Computer'),
                      ('hot_seat', 'Two players'),
                    ])
                      Padding(
                        padding: const EdgeInsets.only(right: 8, top: 8),
                        child: _FilterChip(
                          label: kind.$2,
                          selected: _showing.contains(kind.$1),
                          onTap: () => _toggle(kind.$1),
                        ),
                      ),
                  ],
                ),
              ),
              Expanded(child: _body()),
            ],
          ),
        ),
      );

  Widget _body() {
    if (!_loaded) {
      return const Center(child: CircularProgressIndicator(color: brass));
    }
    if (_games == null) {
      return _Empty(
        title: 'Could not load your games',
        detail: 'Your online games live on the server. Pull down to try again.',
        onRetry: _load,
      );
    }
    if (_games!.isEmpty) {
      return const _Empty(
        title: 'No games yet',
        detail: 'Play someone online or take on the computer, and every game '
            'you finish turns up here.',
      );
    }
    final visible = _visible;
    return RefreshIndicator(
      color: brass,
      backgroundColor: raised,
      onRefresh: _load,
      child: visible.isEmpty
          ? ListView(
              children: const [
                SizedBox(height: 80),
                Center(
                  child: Text(
                    'Nothing matches those filters.',
                    style: TextStyle(color: muted),
                  ),
                ),
              ],
            )
          : ListView.builder(
              padding: const EdgeInsets.fromLTRB(20, 4, 20, 28),
              itemCount: visible.length,
              itemBuilder: (context, i) => _GameRow(
                game: visible[i],
                // Null leaves the row as a record rather than a control, which
                // is what it is with review switched off.
                onTap: _flag(Feature.analysis)
                    ? () => _review(visible[i])
                    : null,
              ),
            ),
    );
  }
}

class _Empty extends StatelessWidget {
  const _Empty({required this.title, required this.detail, this.onRetry});

  final String title;
  final String detail;
  final VoidCallback? onRetry;

  @override
  Widget build(BuildContext context) => Center(
        child: Padding(
          padding: const EdgeInsets.all(32),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(
                title,
                style: const TextStyle(
                  color: buff,
                  fontSize: 17,
                  fontWeight: FontWeight.w700,
                ),
              ),
              const SizedBox(height: 8),
              Text(
                detail,
                textAlign: TextAlign.center,
                style: const TextStyle(color: muted, height: 1.45),
              ),
              if (onRetry != null) ...[
                const SizedBox(height: 18),
                OutlinedButton(
                  onPressed: onRetry,
                  style: OutlinedButton.styleFrom(
                    foregroundColor: buff,
                    side: const BorderSide(color: hairline),
                  ),
                  child: const Text('Try again'),
                ),
              ],
            ],
          ),
        ),
      );
}

class _GameRow extends StatelessWidget {
  const _GameRow({required this.game, this.onTap});

  final HistoryEntry game;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final colour = switch (game.outcome) {
      'win' => winGreen,
      'loss' => const Color(0xFFC0563F),
      _ => muted,
    };
    final delta = game.ratingDelta;

    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(8),
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 11, horizontal: 4),
        child: Row(
          children: [
            Container(
              width: 8,
              height: 8,
              decoration: BoxDecoration(color: colour, shape: BoxShape.circle),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Flexible(
                        child: Text(
                          game.opponent,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: const TextStyle(
                            color: buff,
                            fontSize: 14.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                      const SizedBox(width: 8),
                      _Tag(label: game.tag, online: game.isOnline),
                    ],
                  ),
                  const SizedBox(height: 2),
                  Text(
                    game.subtitle,
                    style: const TextStyle(color: muted, fontSize: 11.5),
                  ),
                ],
              ),
            ),
            if (delta != null && delta != 0)
              Text(
                delta > 0 ? '+$delta' : '$delta',
                style: TextStyle(
                  color: delta > 0 ? winGreen : const Color(0xFFC0563F),
                  fontSize: 14,
                  fontWeight: FontWeight.w700,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            const SizedBox(width: 6),
            const Icon(Icons.chevron_right, color: muted, size: 18),
          ],
        ),
      ),
    );
  }
}

class _Tag extends StatelessWidget {
  const _Tag({required this.label, required this.online});

  final String label;
  final bool online;

  @override
  Widget build(BuildContext context) => Container(
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(4),
          border: Border.all(
            color: online ? brass.withValues(alpha: 0.6) : hairline,
          ),
        ),
        child: Text(
          label,
          style: TextStyle(
            color: online ? brass : muted,
            fontSize: 9.5,
            fontWeight: FontWeight.w700,
            letterSpacing: 0.4,
          ),
        ),
      );
}

class _FilterChip extends StatelessWidget {
  const _FilterChip({
    required this.label,
    required this.selected,
    required this.onTap,
  });

  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(8),
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: selected ? brass : hairline),
            color: selected ? const Color(0xFF23392E) : Colors.transparent,
          ),
          child: Text(
            label,
            style: TextStyle(
              color: selected ? buff : muted,
              fontSize: 13.5,
              fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
            ),
          ),
        ),
      );
}
