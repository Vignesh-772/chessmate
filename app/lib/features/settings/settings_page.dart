import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/settings.dart';
import '../../core/theme.dart';
import '../board/chess_board.dart';

class SettingsPage extends StatelessWidget {
  const SettingsPage({super.key});

  @override
  Widget build(BuildContext context) {
    final settings = Settings.instance;
    return Scaffold(
      appBar: AppBar(title: const Text('Settings')),
      body: ListenableBuilder(
        listenable: settings,
        builder: (context, _) => ListView(
          padding: const EdgeInsets.symmetric(vertical: 8),
          children: [
            const _SectionHeader('Board'),
            RadioGroup<String>(
              groupValue: settings.palette.name,
              onChanged: (name) {
                if (name != null) {
                  settings.setPalette(BoardPalette.byName(name));
                }
              },
              child: Column(
                children: [
                  for (final palette in BoardPalette.all)
                    RadioListTile<String>(
                      value: palette.name,
                      title: Text(palette.name),
                      secondary: _PaletteSwatch(palette: palette),
                    ),
                ],
              ),
            ),
            const Divider(height: 24),
            const _SectionHeader('Play'),
            SwitchListTile(
              value: settings.sound,
              onChanged: settings.setSound,
              title: const Text('Sound'),
              subtitle: const Text('Moves, captures, check and game end'),
            ),
            SwitchListTile(
              value: settings.threatsByDefault,
              onChanged: settings.setThreatsByDefault,
              title: const Text('Show threats by default'),
              subtitle: const Text(
                'Shade every square your opponent attacks. You can still '
                'toggle it during a game.',
              ),
            ),
            const Divider(height: 24),
            const _SectionHeader('Preview'),
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 4, 20, 24),
              child: AspectRatio(
                aspectRatio: 1,
                child: ChessBoard(
                  position: Chess.fromSetup(
                    Setup.parseFen(
                      'r1bqkb1r/pppp1ppp/2n2n2/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4',
                    ),
                  ),
                  palette: settings.palette,
                  lastMove: NormalMove.fromUci('f1c4'),
                  showThreats: settings.threatsByDefault,
                  hint: NormalMove.fromUci('e1g1'),
                  interactive: false,
                  onMove: (_) {},
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _SectionHeader extends StatelessWidget {
  const _SectionHeader(this.title);
  final String title;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(20, 12, 20, 4),
    child: Text(
      title.toUpperCase(),
      style: Theme.of(context).textTheme.labelSmall?.copyWith(
        letterSpacing: 1.4,
        color: Theme.of(context).colorScheme.onSurfaceVariant,
      ),
    ),
  );
}

class _PaletteSwatch extends StatelessWidget {
  const _PaletteSwatch({required this.palette});
  final BoardPalette palette;

  @override
  Widget build(BuildContext context) {
    Widget square(Color colour) =>
        SizedBox(width: 13, height: 13, child: ColoredBox(color: colour));
    return SizedBox(
      width: 26,
      height: 26,
      child: Column(
        children: [
          Row(children: [square(palette.light), square(palette.dark)]),
          Row(children: [square(palette.dark), square(palette.light)]),
        ],
      ),
    );
  }
}
