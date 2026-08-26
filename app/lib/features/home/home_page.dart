import 'dart:math';

import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/auth/auth_client.dart';
import '../account/sign_in.dart';
import '../engine/difficulty.dart';
import '../pieces/clay_piece.dart';
import '../play_offline/hot_seat_page.dart';
import '../play_offline/play_computer_page.dart';
import '../play_online/match_client.dart';
import '../play_online/online_game_page.dart';
import '../puzzles/puzzle.dart';
import '../puzzles/puzzle_page.dart';
import '../settings/settings_page.dart';
import 'strength_ladder.dart';

// The landing screen runs on its own dark ground rather than the Material
// surface. It is the one screen that is a shop window rather than a workspace,
// and the pieces read best lit against something deep.
const _ground = Color(0xFF10201A);
const _raised = Color(0xFF16291F);
const _buff = Color(0xFFE8EBE3);
const _muted = Color(0xFF8FA396);
const _brass = Color(0xFFC9A227);
const _hairline = Color(0xFF23392E);

class HomePage extends StatefulWidget {
  const HomePage({super.key, this.auth, this.apiBaseUrl});

  /// Injected in tests; built from the configured API base otherwise.
  final AuthClient? auth;
  final String? apiBaseUrl;

  @override
  State<HomePage> createState() => _HomePageState();
}

class _HomePageState extends State<HomePage> {
  final _ladder = DifficultyLadder.defaults();
  int _level = 3;

  /// Null means "let the computer decide", which is what most players want.
  Side? _preferredSide;

  static const _defaultApi = String.fromEnvironment(
    'CHESSMATE_API',
    defaultValue: 'http://localhost:8080',
  );

  String get _api => widget.apiBaseUrl ?? _defaultApi;
  late final AuthClient _auth = widget.auth ?? AuthClient(baseUrl: _api);
  bool _connecting = false;

  DifficultyLevel get _opponent => _ladder.byLevel(_level);

  Side _resolveSide() =>
      _preferredSide ?? (Random().nextBool() ? Side.white : Side.black);

  void _play() {
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) =>
            PlayComputerPage(level: _opponent, playerSide: _resolveSide()),
      ),
    );
  }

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

  /// Signs in if needed, then opens an online game.
  ///
  /// Guest sign-in is deliberately one tap: making somebody create an account
  /// before they have played a single game is how you lose them.
  Future<void> _playOnline(String timeControl) async {
    setState(() => _connecting = true);
    final outcome = await ensureSignedIn(context, _auth);
    if (!mounted) return;
    setState(() => _connecting = false);

    // Cancelled means they backed out of the age gate or chose to play
    // offline. Neither is an error and neither deserves a message.
    if (outcome != SignInOutcome.signedIn) return;

    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => OnlineGamePage(
          client: MatchClient(
            baseUrl: _api.replaceFirst('http', 'ws'),
            accessToken: _auth.accessToken!,
          ),
          timeControl: timeControl,
          apiBaseUrl: _api,
          accessToken: _auth.accessToken!,
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final reduceMotion = MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    final saved = PuzzleStore.instance.saved.length;

    return Scaffold(
      backgroundColor: _ground,
      body: SafeArea(
        child: CustomScrollView(
          slivers: [
            SliverToBoxAdapter(child: _masthead()),
            SliverToBoxAdapter(child: _opponentHero(reduceMotion)),
            SliverToBoxAdapter(child: _sideAndPlay()),
            SliverToBoxAdapter(child: _elsewhere(saved)),
          ],
        ),
      ),
    );
  }

  Widget _masthead() => Padding(
        padding: const EdgeInsets.fromLTRB(24, 14, 12, 0),
        child: Row(
          children: [
            const Expanded(
              child: Text(
                'ChessMate',
                style: TextStyle(
                  color: _buff,
                  fontSize: 30,
                  height: 1,
                  fontWeight: FontWeight.w800,
                  letterSpacing: -1.1,
                ),
              ),
            ),
            IconButton(
              tooltip: 'Settings',
              icon: const Icon(Icons.settings_outlined, color: _muted),
              onPressed: () => Navigator.of(context).push(
                MaterialPageRoute<void>(builder: (_) => const SettingsPage()),
              ),
            ),
          ],
        ),
      );

  /// The chosen opponent, standing on a board square.
  ///
  /// This is the screen's thesis: you are picking somebody to play, so show
  /// them. The square alternates with level parity, so stepping the ladder
  /// walks you along a rank.
  Widget _opponentHero(bool reduceMotion) {
    final opponent = _opponent;
    return Column(
      children: [
        const SizedBox(height: 6),
        SizedBox(
          height: 190,
          child: Center(
            child: AnimatedSwitcher(
              duration:
                  reduceMotion ? Duration.zero : const Duration(milliseconds: 260),
              switchInCurve: Curves.easeOutCubic,
              transitionBuilder: (child, animation) => FadeTransition(
                opacity: animation,
                child: SlideTransition(
                  position: Tween(
                    begin: const Offset(0, 0.06),
                    end: Offset.zero,
                  ).animate(animation),
                  child: child,
                ),
              ),
              child: PieceOnSquare(
                key: ValueKey(_level),
                role: pieceForLevel(_level),
                // Always the opposite of the square it stands on. Which colour
                // you actually play is chosen below and is not known yet, so
                // this is free to be whatever reads best.
                side: _level.isOdd ? Side.black : Side.white,
                squareIsLight: _level.isOdd,
                size: 178,
              ),
            ),
          ),
        ),
        const SizedBox(height: 14),
        Text(
          opponent.name,
          style: const TextStyle(
            color: _buff,
            fontSize: 27,
            height: 1.05,
            fontWeight: FontWeight.w700,
            letterSpacing: -0.6,
          ),
        ),
        const SizedBox(height: 5),
        Text(
          'Level ${opponent.level}  ·  around ${opponent.targetElo}',
          style: const TextStyle(
            color: _muted,
            fontSize: 12.5,
            fontWeight: FontWeight.w600,
            letterSpacing: 0.4,
            fontFeatures: [FontFeature.tabularFigures()],
          ),
        ),
        const SizedBox(height: 10),
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 42),
          child: Text(
            opponent.description,
            textAlign: TextAlign.center,
            style: const TextStyle(color: _muted, fontSize: 14, height: 1.35),
          ),
        ),
        const SizedBox(height: 22),
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 20),
          child: StrengthLadder(
            count: _ladder.levels.length,
            selected: _level,
            onSelect: (level) => setState(() => _level = level),
          ),
        ),
      ],
    );
  }

  Widget _sideAndPlay() => Padding(
        padding: const EdgeInsets.fromLTRB(20, 18, 20, 26),
        child: Column(
          children: [
            SizedBox(
              width: double.infinity,
              height: 54,
              child: FilledButton(
                onPressed: _play,
                style: FilledButton.styleFrom(
                  backgroundColor: _brass,
                  foregroundColor: _ground,
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(10),
                  ),
                ),
                child: const Text(
                  'Play',
                  style: TextStyle(
                    fontSize: 17,
                    fontWeight: FontWeight.w800,
                    letterSpacing: 0.2,
                  ),
                ),
              ),
            ),
            const SizedBox(height: 14),
            Row(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                const Text('You play  ',
                    style: TextStyle(color: _muted, fontSize: 13)),
                for (final option in const [
                  (Side.white, 'White'),
                  (null, 'Random'),
                  (Side.black, 'Black'),
                ])
                  _SideChoice(
                    label: option.$2,
                    selected: _preferredSide == option.$1,
                    onTap: () => setState(() => _preferredSide = option.$1),
                  ),
              ],
            ),
          ],
        ),
      );

  Widget _elsewhere(int savedPuzzles) => Container(
        decoration: const BoxDecoration(
          color: _raised,
          border: Border(top: BorderSide(color: _hairline)),
        ),
        padding: const EdgeInsets.fromLTRB(20, 20, 20, 30),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const _Eyebrow('Online'),
            const SizedBox(height: 10),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final control in const ['1+0', '3+2', '5+0', '10+0'])
                  _Chip(
                    label: control,
                    onTap: _connecting ? null : () => _playOnline(control),
                  ),
              ],
            ),
            if (_connecting)
              const Padding(
                padding: EdgeInsets.only(top: 12),
                child: LinearProgressIndicator(
                  color: _brass,
                  backgroundColor: _hairline,
                ),
              ),
            const SizedBox(height: 24),
            const _Eyebrow('Practise'),
            const SizedBox(height: 10),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                _Chip(label: 'Daily puzzle', onTap: _openDaily),
                _Chip(
                  label: savedPuzzles == 0
                      ? 'Your mistakes'
                      : 'Your mistakes ($savedPuzzles)',
                  onTap: savedPuzzles == 0 ? null : _openMistakes,
                ),
              ],
            ),
            const SizedBox(height: 24),
            const _Eyebrow('Same phone'),
            const SizedBox(height: 10),
            _Chip(
              label: 'Two players',
              onTap: () => Navigator.of(context).push(
                MaterialPageRoute<void>(builder: (_) => const HotSeatPage()),
              ),
            ),
          ],
        ),
      );
}

class _Eyebrow extends StatelessWidget {
  const _Eyebrow(this.text);
  final String text;

  @override
  Widget build(BuildContext context) => Text(
        text.toUpperCase(),
        style: const TextStyle(
          color: _muted,
          fontSize: 10.5,
          fontWeight: FontWeight.w700,
          letterSpacing: 1.6,
        ),
      );
}

class _Chip extends StatelessWidget {
  const _Chip({required this.label, required this.onTap});
  final String label;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final enabled = onTap != null;
    return Material(
      color: Colors.transparent,
      child: InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(8),
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: enabled ? _hairline : _hairline),
            color: enabled ? const Color(0xFF1C3327) : Colors.transparent,
          ),
          child: Text(
            label,
            style: TextStyle(
              color: enabled ? _buff : _muted.withValues(alpha: 0.5),
              fontSize: 14,
              fontWeight: FontWeight.w600,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
        ),
      ),
    );
  }
}

class _SideChoice extends StatelessWidget {
  const _SideChoice({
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
        borderRadius: BorderRadius.circular(6),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
          child: Text(
            label,
            style: TextStyle(
              color: selected ? _buff : _muted,
              fontSize: 13,
              fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
              decoration: selected ? TextDecoration.underline : null,
              decorationColor: _brass,
              decorationThickness: 2,
            ),
          ),
        ),
      );
}
