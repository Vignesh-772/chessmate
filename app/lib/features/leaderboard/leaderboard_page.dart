import 'package:flutter/material.dart';

import '../home/home_style.dart';
import '../profile/profile.dart';
import '../profile/profile_page.dart';
import 'leaderboard.dart';

/// Top players in one speed pool.
class LeaderboardPage extends StatefulWidget {
  const LeaderboardPage({
    super.key,
    required this.client,
    required this.profiles,
    this.speed = 'blitz',
  });

  final LeaderboardClient client;

  /// Tapping a name opens their profile, which needs its own client.
  final ProfileClient profiles;
  final String speed;

  @override
  State<LeaderboardPage> createState() => _LeaderboardPageState();
}

class _LeaderboardPageState extends State<LeaderboardPage> {
  static const _pools = ['bullet', 'blitz', 'rapid', 'classical'];

  late String _speed = widget.speed;
  Leaderboard? _board;
  bool _loading = true;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    setState(() => _loading = true);
    final board = await widget.client.fetch(_speed);
    if (!mounted) return;
    setState(() {
      _board = board;
      _loading = false;
    });
  }

  void _select(String speed) {
    if (speed == _speed) return;
    setState(() => _speed = speed);
    _load();
  }

  @override
  Widget build(BuildContext context) {
    final board = _board;
    return Scaffold(
      backgroundColor: ground,
      appBar: AppBar(
        backgroundColor: ground,
        foregroundColor: buff,
        elevation: 0,
        title: const Text('Leaderboard'),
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
                  for (final pool in _pools)
                    Padding(
                      padding: const EdgeInsets.only(right: 8, top: 8),
                      child: _PoolChip(
                        label: pool,
                        selected: pool == _speed,
                        onTap: () => _select(pool),
                      ),
                    ),
                ],
              ),
            ),
            if (board != null && board.yourRank != null)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 4, 20, 8),
                child: Row(
                  children: [
                    const Icon(Icons.person_pin, color: brass, size: 16),
                    const SizedBox(width: 8),
                    Text(
                      'You are ${_ordinal(board.yourRank!)} in $_speed',
                      style: const TextStyle(color: buff, fontSize: 13),
                    ),
                  ],
                ),
              ),
            Expanded(
              child: _loading
                  ? const Center(child: CircularProgressIndicator(color: brass))
                  : _Body(
                      board: board,
                      onRetry: _load,
                      onOpen: (entry) => Navigator.of(context).push(
                        MaterialPageRoute<void>(
                          builder: (_) => ProfilePage(
                            client: widget.profiles,
                            playerId: entry.userId,
                            title: entry.displayName,
                          ),
                        ),
                      ),
                    ),
            ),
          ],
        ),
      ),
    );
  }
}

String _ordinal(int n) {
  if (n % 100 >= 11 && n % 100 <= 13) return '${n}th';
  return switch (n % 10) {
    1 => '${n}st',
    2 => '${n}nd',
    3 => '${n}rd',
    _ => '${n}th',
  };
}

class _Body extends StatelessWidget {
  const _Body({
    required this.board,
    required this.onRetry,
    required this.onOpen,
  });

  final Leaderboard? board;
  final VoidCallback onRetry;
  final void Function(LeaderboardEntry) onOpen;

  @override
  Widget build(BuildContext context) {
    if (board == null) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(32),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              const Text(
                'Could not load the leaderboard.',
                style: TextStyle(color: muted),
              ),
              const SizedBox(height: 14),
              OutlinedButton(
                onPressed: onRetry,
                style: OutlinedButton.styleFrom(
                  foregroundColor: buff,
                  side: const BorderSide(color: hairline),
                ),
                child: const Text('Try again'),
              ),
            ],
          ),
        ),
      );
    }
    if (board!.entries.isEmpty) {
      return const Center(
        child: Padding(
          padding: EdgeInsets.all(32),
          child: Text(
            'Nobody is ranked here yet. A rating joins the board once it has '
            'settled — about five games.',
            textAlign: TextAlign.center,
            style: TextStyle(color: muted, height: 1.45),
          ),
        ),
      );
    }
    return ListView.builder(
      padding: const EdgeInsets.symmetric(horizontal: 20),
      itemCount: board!.entries.length,
      itemBuilder: (context, i) => _Row(
        entry: board!.entries[i],
        onTap: () => onOpen(board!.entries[i]),
      ),
    );
  }
}

class _Row extends StatelessWidget {
  const _Row({required this.entry, required this.onTap});
  final LeaderboardEntry entry;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    // The top three get the accent; beyond that a medal for everyone is no
    // distinction at all.
    final top = entry.rank <= 3;
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(8),
      child: Container(
        margin: const EdgeInsets.symmetric(vertical: 3),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 11),
        decoration: BoxDecoration(
          color: entry.isYou ? const Color(0xFF1C3327) : null,
          borderRadius: BorderRadius.circular(8),
          border: entry.isYou
              ? Border.all(color: brass.withValues(alpha: 0.5))
              : null,
        ),
        child: Row(
          children: [
            SizedBox(
              width: 30,
              child: Text(
                '${entry.rank}',
                style: TextStyle(
                  color: top ? brass : muted,
                  fontSize: 15,
                  fontWeight: FontWeight.w800,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            ),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    entry.displayName,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(
                      color: buff,
                      fontSize: 15,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  const SizedBox(height: 2),
                  Text(
                    '${entry.publicId}  ·  ${entry.gamesPlayed} games',
                    style: const TextStyle(color: muted, fontSize: 11.5),
                  ),
                ],
              ),
            ),
            Text(
              '${entry.rating}',
              style: const TextStyle(
                color: buff,
                fontSize: 17,
                fontWeight: FontWeight.w800,
                fontFeatures: [FontFeature.tabularFigures()],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _PoolChip extends StatelessWidget {
  const _PoolChip({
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
            label[0].toUpperCase() + label.substring(1),
            style: TextStyle(
              color: selected ? buff : muted,
              fontSize: 13.5,
              fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
            ),
          ),
        ),
      );
}
