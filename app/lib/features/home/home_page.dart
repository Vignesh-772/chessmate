import 'dart:math';

import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../engine/difficulty.dart';
import '../play_offline/hot_seat_page.dart';
import '../puzzles/puzzle.dart';
import '../puzzles/puzzle_page.dart';
import '../settings/settings_page.dart';
import '../play_offline/play_computer_page.dart';

class HomePage extends StatefulWidget {
  const HomePage({super.key});

  @override
  State<HomePage> createState() => _HomePageState();
}

class _HomePageState extends State<HomePage> {
  /// Null means "let the computer decide", which is what most players want.
  Side? _preferredSide;

  Side _resolveSide() =>
      _preferredSide ?? (Random().nextBool() ? Side.white : Side.black);

  Future<void> _openDaily() async {
    final puzzle = await PuzzleStore.instance.daily(DateTime.now());
    if (!mounted || puzzle == null) return;
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => PuzzlePage(puzzles: [puzzle], title: 'Daily puzzle'),
      ),
    );
  }

  Future<void> _openMistakes() async {
    final saved = PuzzleStore.instance.saved;
    if (saved.isEmpty) return;
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => PuzzlePage(puzzles: saved, title: 'Your mistakes'),
      ),
    );
    if (mounted) setState(() {});
  }

  void _play(DifficultyLevel level) {
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) =>
            PlayComputerPage(level: level, playerSide: _resolveSide()),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final ladder = DifficultyLadder.defaults();

    return Scaffold(
      body: SafeArea(
        child: ListView(
          padding: const EdgeInsets.fromLTRB(20, 28, 20, 32),
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    'ChessMate',
                    style: theme.textTheme.displaySmall?.copyWith(
                      fontWeight: FontWeight.w700,
                      letterSpacing: -1,
                    ),
                  ),
                ),
                IconButton(
                  tooltip: 'Settings',
                  icon: const Icon(Icons.settings_outlined),
                  onPressed: () => Navigator.of(context).push(
                    MaterialPageRoute<void>(
                      builder: (_) => const SettingsPage(),
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 4),
            Text(
              'Play the computer at eight strengths, or pass the phone.',
              style: theme.textTheme.bodyMedium?.copyWith(
                color: theme.colorScheme.onSurfaceVariant,
              ),
            ),
            const SizedBox(height: 28),

            Text(
              'YOU PLAY',
              style: theme.textTheme.labelSmall?.copyWith(
                letterSpacing: 1.4,
                color: theme.colorScheme.onSurfaceVariant,
              ),
            ),
            const SizedBox(height: 8),
            SegmentedButton<Side?>(
              segments: const [
                ButtonSegment(value: Side.white, label: Text('White')),
                ButtonSegment(value: null, label: Text('Random')),
                ButtonSegment(value: Side.black, label: Text('Black')),
              ],
              selected: {_preferredSide},
              showSelectedIcon: false,
              onSelectionChanged: (s) =>
                  setState(() => _preferredSide = s.first),
            ),
            const SizedBox(height: 28),

            Text(
              'OPPONENT',
              style: theme.textTheme.labelSmall?.copyWith(
                letterSpacing: 1.4,
                color: theme.colorScheme.onSurfaceVariant,
              ),
            ),
            const SizedBox(height: 8),
            for (final level in ladder.levels)
              _LevelTile(level: level, onTap: () => _play(level)),

            const SizedBox(height: 28),
            Text(
              'PUZZLES',
              style: theme.textTheme.labelSmall?.copyWith(
                letterSpacing: 1.4,
                color: theme.colorScheme.onSurfaceVariant,
              ),
            ),
            const SizedBox(height: 8),
            Row(
              spacing: 10,
              children: [
                Expanded(
                  child: OutlinedButton.icon(
                    onPressed: _openDaily,
                    icon: const Icon(Icons.today_outlined),
                    label: const Text('Daily'),
                  ),
                ),
                Expanded(
                  child: OutlinedButton.icon(
                    onPressed: PuzzleStore.instance.saved.isEmpty
                        ? null
                        : _openMistakes,
                    icon: const Icon(Icons.history_edu_outlined),
                    label: Text(
                      'Your mistakes (${PuzzleStore.instance.saved.length})',
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 28),
            const Divider(),
            const SizedBox(height: 12),
            OutlinedButton.icon(
              onPressed: () => Navigator.of(context).push(
                MaterialPageRoute<void>(builder: (_) => const HotSeatPage()),
              ),
              icon: const Icon(Icons.people_outline),
              label: const Text('Two players on this device'),
            ),
          ],
        ),
      ),
    );
  }
}

class _LevelTile extends StatelessWidget {
  const _LevelTile({required this.level, required this.onTap});

  final DifficultyLevel level;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Material(
        color: theme.colorScheme.surfaceContainerHighest,
        borderRadius: BorderRadius.circular(10),
        child: InkWell(
          borderRadius: BorderRadius.circular(10),
          onTap: onTap,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
            child: Row(
              children: [
                // Filled pips read as strength at a glance, without a number
                // pretending to more precision than a rating estimate has.
                SizedBox(
                  width: 46,
                  child: Text(
                    '${level.level}',
                    style: theme.textTheme.titleLarge?.copyWith(
                      fontWeight: FontWeight.w700,
                      color: theme.colorScheme.primary,
                    ),
                  ),
                ),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        level.name,
                        style: theme.textTheme.titleSmall?.copyWith(
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      Text(
                        '~${level.targetElo} · '
                        '${level.blunders ? "makes mistakes" : "plays its best"}',
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: theme.colorScheme.onSurfaceVariant,
                        ),
                      ),
                    ],
                  ),
                ),
                Icon(
                  Icons.chevron_right,
                  color: theme.colorScheme.onSurfaceVariant,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
