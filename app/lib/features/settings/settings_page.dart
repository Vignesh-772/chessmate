import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/auth/auth_client.dart';
import '../../core/settings.dart';
import '../../core/theme.dart';
import '../about/about_page.dart';
import '../account/delete_account.dart';
import '../feedback/report_sheet.dart';
import '../board/chess_board.dart';
import '../pieces/piece_set.dart';
import '../engine/difficulty.dart';

class SettingsPage extends StatelessWidget {
  const SettingsPage({super.key, this.auth});

  /// Absent where there is no session to act on. The delete entry needs one,
  /// and so does the store-reviewer sign-in behind the diagnostics screen;
  /// both hide rather than appearing dead.
  final AuthClient? auth;

  @override
  Widget build(BuildContext context) {
    final settings = Settings.instance;
    return Scaffold(
      appBar: AppBar(title: const Text('Settings')),
      body: ListenableBuilder(
        // Both, because the account entries below depend on the session and
        // the rest depends on preferences. Listening to only one leaves a
        // "Sign out" button on screen after signing out.
        listenable: Listenable.merge([settings, ?auth]),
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
            const _SectionHeader('Pieces'),
            RadioGroup<String>(
              groupValue: settings.pieceSet.id,
              onChanged: (id) {
                if (id != null) settings.setPieceSet(PieceSets.byId(id));
              },
              child: Column(
                children: [
                  for (final set in PieceSets.all)
                    RadioListTile<String>(
                      value: set.id,
                      title: Text(set.name),
                      subtitle: Text(
                        // A set that is not ours must show where it came
                        // from: an attribution nobody can see is not one, and
                        // it is a licence condition rather than a courtesy.
                        set.attribution == null
                            ? set.description
                            : '${set.description}\n${set.attribution}',
                      ),
                      secondary: SizedBox.square(
                        dimension: 40,
                        child: set.piece(
                          Role.knight,
                          Side.white,
                          size: 40,
                          shadow: false,
                        ),
                      ),
                    ),
                ],
              ),
            ),
            const Divider(height: 24),
            const _SectionHeader('Computer'),
            _LevelSlider(
              level: settings.defaultLevel,
              onChanged: settings.setDefaultLevel,
            ),
            const Divider(height: 24),
            const _SectionHeader('Feedback'),
            SwitchListTile(
              value: settings.sound,
              onChanged: settings.setSound,
              title: const Text('Sound'),
              subtitle: const Text('Moves, captures, check and game end'),
            ),
            SwitchListTile(
              value: settings.haptics,
              onChanged: settings.setHaptics,
              title: const Text('Vibration'),
              subtitle: const Text(
                'Separate from sound, so a phone on silent can still tell you '
                'that you took a piece.',
              ),
            ),
            SwitchListTile(
              value: settings.evalBar,
              onChanged: settings.setEvalBar,
              title: const Text('Evaluation bar'),
              subtitle: const Text('A bar beside the board showing who is ahead'),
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
            SwitchListTile(
              value: settings.coachByDefault,
              onChanged: settings.setCoachByDefault,
              title: const Text('Coach by default'),
              subtitle: const Text(
                'Offline games grade each of your moves as you make them and '
                'show what was best instead. You can still toggle it during '
                'a game.',
              ),
            ),
            const Divider(height: 24),
            ListTile(
              leading: const Icon(Icons.flag_outlined),
              title: const Text('Report a problem'),
              subtitle: const Text('Goes off with your build number attached'),
              trailing: const Icon(Icons.chevron_right),
              onTap: () => ReportSheet.show(context),
            ),
            ListTile(
              leading: const Icon(Icons.info_outline),
              title: const Text('About ChessMate'),
              subtitle: const Text('Version, and what it is built on'),
              trailing: const Icon(Icons.chevron_right),
              onTap: () => Navigator.of(context).push(
                MaterialPageRoute<void>(builder: (_) => AboutPage(auth: auth)),
              ),
            ),
            if (auth?.isSignedIn ?? false) ...[
              const Divider(height: 24),
              const _SectionHeader('Account'),
              // There was no way out of an account at all — only deleting one.
              // Handing somebody a door marked "erase everything" when what
              // they wanted was to hand the phone to a friend is not a choice.
              ListTile(
                leading: const Icon(Icons.logout),
                title: const Text('Sign out'),
                subtitle: const Text(
                  'Keeps your account. Games saved on this phone stay here.',
                ),
                trailing: const Icon(Icons.chevron_right),
                onTap: () async {
                  final messenger = ScaffoldMessenger.of(context);
                  await auth!.signOut();
                  messenger.showSnackBar(
                    const SnackBar(content: Text('Signed out.')),
                  );
                },
              ),
              ListTile(
                leading: Icon(
                  Icons.delete_outline,
                  color: Theme.of(context).colorScheme.error,
                ),
                title: Text(
                  'Delete account',
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
                subtitle: const Text(
                  'Signs you out now; erased for good in 24 hours',
                ),
                trailing: const Icon(Icons.chevron_right),
                onTap: () => DeleteAccount.show(context, auth!),
              ),
            ],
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

/// The rung the offline tab opens on.
///
/// A slider rather than a list of eight radio buttons: the levels are ordered
/// and the choice is "a bit harder", not "this specific one".
class _LevelSlider extends StatelessWidget {
  const _LevelSlider({required this.level, required this.onChanged});

  final int level;
  final ValueChanged<int> onChanged;

  @override
  Widget build(BuildContext context) {
    final ladder = DifficultyLadder.defaults();
    final chosen = ladder.byLevel(level);
    return Padding(
      padding: const EdgeInsets.fromLTRB(20, 4, 20, 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            'Starting level: ${chosen.name}',
            style: Theme.of(context).textTheme.titleSmall,
          ),
          const SizedBox(height: 2),
          Text(
            '${chosen.description}  Around ${chosen.targetElo}.',
            style: Theme.of(context).textTheme.bodySmall?.copyWith(
                  color: Theme.of(context).colorScheme.onSurfaceVariant,
                ),
          ),
          Slider(
            value: level.toDouble(),
            min: 1,
            max: 8,
            divisions: 7,
            label: chosen.name,
            onChanged: (v) => onChanged(v.round()),
          ),
        ],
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
