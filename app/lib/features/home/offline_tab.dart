import 'dart:math';

import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../engine/difficulty.dart';
import '../pieces/clay_piece.dart';
import '../play_offline/hot_seat_page.dart';
import '../play_offline/play_computer_page.dart';
import '../history/history_page.dart';
import '../puzzles/puzzle.dart';
import '../puzzles/puzzle_page.dart';

import 'dart:async';

import '../../core/config/app_config.dart';
import '../../core/config/config_client.dart';
import '../../core/settings.dart';
import '../tutorial/lesson.dart';
import '../tutorial/tutorial_page.dart';
import '../../core/storage/game_store.dart';
import 'home_style.dart';
import 'strength_ladder.dart';

/// Everything that works with no server: the computer, puzzles, and two people
/// on one phone.
class OfflineTab extends StatefulWidget {
  const OfflineTab({super.key, this.config});

  /// Which features are on. Null means everything, which is what a test and a
  /// config outage both look like.
  final ConfigClient? config;

  @override
  State<OfflineTab> createState() => _OfflineTabState();
}

class _OfflineTabState extends State<OfflineTab> {
  /// The ladder as the server serves it, falling back to what shipped.
  ///
  /// This is the whole point of serving it: the rungs can be rebalanced from
  /// telemetry without anybody installing anything. A config outage gives the
  /// compiled-in ladder, which is why that is a real fallback and not dead
  /// code.
  late final DifficultyLadder _ladder = _resolveLadder();

  /// How many finished games this device has kept. Drives whether there is
  /// anything worth opening the games list for.
  int _played = 0;

  /// Nobody has played a game or opened a lesson on this device yet.
  bool get _isNewHere =>
      _played == 0 &&
      _resumable == null &&
      TutorialProgress.instance.completed == 0;

  DifficultyLadder _resolveLadder() {
    final served = widget.config?.config.difficulty;
    if (served == null || served.isEmpty) return DifficultyLadder.defaults();
    try {
      return DifficultyLadder.fromJson(served);
    } on Object {
      // A malformed ladder must not make the game unplayable.
      return DifficultyLadder.defaults();
    }
  }

  bool _flag(String name) => widget.config?.config.flag(name) ?? true;

  /// Opens on the level the player settled on last time, so somebody who has
  /// found their rung does not have to find it again.
  late int _level = Settings.instance.defaultLevel.clamp(
    1,
    _ladder.levels.length,
  );

  /// Null means "let the computer decide", which is what most players want.
  Side? _preferredSide;

  /// Null is an untimed game, and is the default: most people playing the
  /// computer on a phone are doing it in gaps, and a clock turns that into a
  /// game you lose by putting your phone down.
  String? _timeControl;

  /// Whether the next game opens with the coach. Seeded from the setting and
  /// remembered as soon as it is changed, like the level: a choice made on
  /// this screen is the choice they want next time.
  bool _coach = Settings.instance.coachByDefault;

  DifficultyLevel get _opponent => _ladder.byLevel(_level);

  SavedGame? _resumable;

  @override
  void initState() {
    super.initState();
    _loadResumable();
  }

  Future<void> _loadResumable() async {
    await GameStore.instance.load();
    // Loaded here too so the tutorial chip can show progress on first paint
    // rather than after somebody has already tapped past it.
    await TutorialProgress.instance.load();
    if (!mounted) return;
    setState(() {
      _resumable = GameStore.instance.inProgress;
      _played = GameStore.instance.finished.length;
    });
  }

  /// Picks up the unfinished game exactly where it stopped.
  Future<void> _resume(SavedGame game) async {
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => PlayComputerPage(
          level: _ladder.byLevel(game.level),
          playerSide: game.playedWhite ? Side.white : Side.black,
          resumeMoves: game.moves,
          config: widget.config,
          coach: _coach,
        ),
      ),
    );
    if (mounted) await _loadResumable();
  }

  Future<void> _discardResumable() async {
    await GameStore.instance.clearInProgress();
    if (!mounted) return;
    setState(() => _resumable = null);
  }

  Side _resolveSide() =>
      _preferredSide ?? (Random().nextBool() ? Side.white : Side.black);

  void _play() {
    Navigator.of(context)
        .push(
          MaterialPageRoute<void>(
            builder: (_) => PlayComputerPage(
              level: _opponent,
              playerSide: _resolveSide(),
              timeControl: _timeControl,
              config: widget.config,
              coach: _coach,
            ),
          ),
        )
        .then((_) {
          if (mounted) _loadResumable();
        });
  }

  /// The course, opening at the first lesson not yet done.
  Future<void> _openTutorial() async {
    await TutorialProgress.instance.load();
    if (!mounted) return;
    final next = TutorialProgress.instance.next;
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) =>
            TutorialPage(startAt: next == null ? 0 : course.indexOf(next)),
      ),
    );
    if (mounted) setState(() {});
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

  /// Every game this device has recorded.
  ///
  /// The games list used to live only behind the online tab, which meant a
  /// player without an account could finish a hundred games against the
  /// computer and have no way to see one of them — even though every one was
  /// saved on the phone the whole time. Signing in later folds the server's
  /// copy in; it was never the source of them.
  Future<void> _openGames() async {
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => HistoryPage(config: widget.config),
      ),
    );
    if (mounted) setState(() {});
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

  @override
  Widget build(BuildContext context) {
    final reduceMotion = MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    final saved = PuzzleStore.instance.saved.length;

    // Everything about choosing and playing a computer opponent. The switch
    // takes the opponent, the side picker, the Play button and the half-played
    // game together, because a Play button above a hidden opponent, or a
    // resume card for a game that can no longer be resumed, is worse than
    // either the feature or its absence.
    final computer = _flag(Feature.offline);

    return CustomScrollView(
      slivers: [
        // A first-time player lands on a board and a Play button, with the
        // course filed under a chip near the bottom of the page. Somebody who
        // does not know how a knight moves does not scroll looking for a
        // lesson; they tap Play, lose, and leave. This is the one moment the
        // nudge is worth making, and it stops the moment they have used
        // either.
        if (_isNewHere && _flag(Feature.tutorial))
          SliverToBoxAdapter(child: _LearnCard(onStart: _openTutorial)),
        if (_resumable case final game? when computer)
          SliverToBoxAdapter(
            child: _ResumeCard(
              game: game,
              levelName: _ladder.byLevel(game.level).name,
              onResume: () => _resume(game),
              onDiscard: _discardResumable,
            ),
          ),
        if (computer) ...[
          SliverToBoxAdapter(child: _opponentHero(reduceMotion)),
          SliverToBoxAdapter(child: _sideAndPlay()),
        ],
        SliverToBoxAdapter(child: _elsewhere(saved)),
      ],
    );
  }

  /// The chosen opponent, standing on a board square under a spotlight.
  ///
  /// This is the tab's thesis: you are picking somebody to play, so show them.
  /// The square alternates with level parity, so stepping the ladder walks you
  /// along a rank. Behind the piece a faint board fades out from a warm glow:
  /// a stage rather than a flat wall, so the piece reads as standing on
  /// something rather than pasted over the background.
  Widget _opponentHero(bool reduceMotion) {
    final opponent = _opponent;
    return Column(
      children: [
        SizedBox(
          height: 178,
          child: Stack(
            alignment: Alignment.center,
            children: [
              const Positioned.fill(child: _Spotlight()),
              AnimatedSwitcher(
                duration: reduceMotion
                    ? Duration.zero
                    : const Duration(milliseconds: 260),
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
                  // Always the opposite of the square it stands on. Which
                  // colour you actually play is chosen below and is not known
                  // yet, so this is free to be whatever reads best.
                  side: _level.isOdd ? Side.black : Side.white,
                  squareIsLight: _level.isOdd,
                  size: 166,
                ),
              ),
            ],
          ),
        ),
        const SizedBox(height: 4),
        Text(
          opponent.name,
          style: const TextStyle(
            color: buff,
            fontSize: 28,
            height: 1.05,
            fontWeight: FontWeight.w800,
            letterSpacing: -0.8,
          ),
        ),
        const SizedBox(height: 8),
        // One Text on purpose: the landing test finds the level by this label.
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 5),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(999),
            color: brass.withValues(alpha: 0.10),
            border: Border.all(color: brass.withValues(alpha: 0.35)),
          ),
          child: Text(
            'Level ${opponent.level}  ·  around ${opponent.targetElo}',
            style: const TextStyle(
              color: brass,
              fontSize: 12,
              fontWeight: FontWeight.w700,
              letterSpacing: 0.5,
              fontFeatures: [FontFeature.tabularFigures()],
            ),
          ),
        ),
        const SizedBox(height: 10),
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 42),
          child: Text(
            opponent.description,
            textAlign: TextAlign.center,
            style: const TextStyle(color: muted, fontSize: 14, height: 1.35),
          ),
        ),
        const SizedBox(height: 16),
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 20),
          child: StrengthLadder(
            count: _ladder.levels.length,
            selected: _level,
            onSelect: (level) {
              setState(() => _level = level);
              // Remembered as soon as it is chosen: a level picked and then
              // played is the level they want next time.
              unawaited(Settings.instance.setDefaultLevel(level));
            },
          ),
        ),
      ],
    );
  }

  Widget _sideAndPlay() => Padding(
    padding: const EdgeInsets.fromLTRB(20, 12, 20, 26),
    child: Column(
      children: [
        // Play first, options under it: the button is the point of the page
        // and stays above the fold on a short screen; the options are
        // defaults most people never touch.
        PrimaryButton(
          label: 'Play',
          icon: Icons.play_arrow_rounded,
          onPressed: _play,
        ),
        const SizedBox(height: 14),
        Panel(
          padding: const EdgeInsets.fromLTRB(14, 6, 14, 6),
          child: Column(
            children: [
              _OptionRow(
                label: 'Clock',
                icon: Icons.timer_outlined,
                options: [
                  for (final option in const [
                    (null, 'None'),
                    ('3+2', '3+2'),
                    ('5+0', '5+0'),
                    ('10+0', '10+0'),
                  ])
                    _Pill(
                      label: option.$2,
                      selected: _timeControl == option.$1,
                      onTap: () => setState(() => _timeControl = option.$1),
                    ),
                ],
              ),
              const _Rule(),
              _OptionRow(
                label: 'You play',
                icon: Icons.swap_horiz,
                options: [
                  for (final option in const [
                    (Side.white, 'White'),
                    (null, 'Random'),
                    (Side.black, 'Black'),
                  ])
                    _Pill(
                      label: option.$2,
                      selected: _preferredSide == option.$1,
                      onTap: () => setState(() => _preferredSide = option.$1),
                    ),
                ],
              ),
              const _Rule(),
              _OptionRow(
                label: 'Coach',
                icon: Icons.tips_and_updates_outlined,
                options: [
                  for (final option in const [(false, 'Off'), (true, 'On')])
                    _Pill(
                      label: option.$2,
                      selected: _coach == option.$1,
                      onTap: () {
                        setState(() => _coach = option.$1);
                        unawaited(
                          Settings.instance.setCoachByDefault(option.$1),
                        );
                      },
                    ),
                ],
              ),
            ],
          ),
        ),
      ],
    ),
  );

  Widget _elsewhere(int savedPuzzles) {
    final done = TutorialProgress.instance.completed;
    return Container(
      decoration: const BoxDecoration(
        color: raised,
        border: Border(top: BorderSide(color: hairline)),
      ),
      padding: const EdgeInsets.fromLTRB(20, 22, 20, 34),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (_flag(Feature.tutorial)) ...[
            const Eyebrow('Learn'),
            const SizedBox(height: 10),
            Tile(
              icon: Icons.school_outlined,
              label: TutorialProgress.instance.finished
                  ? 'How to play  ·  done'
                  : 'How to play${done > 0 ? '  ·  $done/${course.length}' : ''}',
              detail: TutorialProgress.instance.finished
                  ? 'Every piece, covered'
                  : done > 0
                  ? 'Pick up where you left off'
                  : 'Every piece, one at a time',
              onTap: _openTutorial,
            ),
            const SizedBox(height: 22),
          ],
          if (_flag(Feature.puzzles)) ...[
            const Eyebrow('Practise'),
            const SizedBox(height: 10),
            // Equal heights whatever the two labels wrap to.
            IntrinsicHeight(
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Expanded(
                    child: Tile(
                      compact: true,
                      icon: Icons.wb_sunny_outlined,
                      label: 'Daily puzzle',
                      detail: 'One a day',
                      onTap: _openDaily,
                    ),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Tile(
                      compact: true,
                      icon: Icons.replay_rounded,
                      label: savedPuzzles == 0
                          ? 'Your mistakes'
                          : 'Your mistakes ($savedPuzzles)',
                      detail: savedPuzzles == 0
                          ? 'Saved from your games'
                          : 'Retry what went wrong',
                      onTap: savedPuzzles == 0 ? null : _openMistakes,
                    ),
                  ),
                ],
              ),
            ),
            const SizedBox(height: 22),
          ],
          if (_flag(Feature.hotSeat)) ...[
            const Eyebrow('Same phone'),
            const SizedBox(height: 10),
            Tile(
              icon: Icons.people_outline,
              label: 'Two players',
              detail: 'Pass the phone between moves',
              // Reloaded on the way back so a game those two just finished
              // shows up in the count below without a restart.
              onTap: () => Navigator.of(context)
                  .push(
                    MaterialPageRoute<void>(
                      builder: (_) =>
                          HotSeatPage(config: widget.config, coach: _coach),
                    ),
                  )
                  .then((_) {
                    if (mounted) _loadResumable();
                  }),
            ),
            const SizedBox(height: 22),
          ],
          // Only once there is something to look at. An entry that opens an
          // empty list teaches somebody that the entry is empty.
          if (_played > 0) ...[
            const Eyebrow('Your record'),
            const SizedBox(height: 10),
            Tile(
              icon: Icons.history_rounded,
              label: '$_played finished ${_played == 1 ? 'game' : 'games'}',
              detail: 'Replay and review any of them',
              onTap: _openGames,
            ),
          ],
        ],
      ),
    );
  }
}

/// The warm glow and faint board behind the chosen piece.
///
/// Both fade to nothing at the edges, so the stage has no border to line up
/// with anything and the piece owns the middle of the screen.
class _Spotlight extends StatelessWidget {
  const _Spotlight();

  @override
  Widget build(BuildContext context) => ExcludeSemantics(
    child: ShaderMask(
      blendMode: BlendMode.dstIn,
      shaderCallback: (rect) => const RadialGradient(
        radius: 0.62,
        colors: [Colors.white, Colors.transparent],
        stops: [0.2, 1],
      ).createShader(rect),
      child: DecoratedBox(
        decoration: BoxDecoration(
          gradient: RadialGradient(
            radius: 0.6,
            colors: [
              brass.withValues(alpha: 0.22),
              brass.withValues(alpha: 0.0),
            ],
          ),
        ),
        child: CustomPaint(painter: _BoardGhostPainter()),
      ),
    ),
  );
}

/// Alternating squares in a whisper of the buff, sized so about seven fit
/// across a phone.
class _BoardGhostPainter extends CustomPainter {
  @override
  void paint(Canvas canvas, Size size) {
    const cell = 52.0;
    final paint = Paint()..color = buff.withValues(alpha: 0.055);
    final columns = (size.width / cell).ceil() + 1;
    final rows = (size.height / cell).ceil() + 1;
    // Centred so a square, not a seam, sits under the piece.
    final dx = (size.width - columns * cell) / 2;
    final dy = (size.height - rows * cell) / 2;
    for (var r = 0; r < rows; r++) {
      for (var c = 0; c < columns; c++) {
        if ((r + c).isOdd) continue;
        canvas.drawRect(
          Rect.fromLTWH(dx + c * cell, dy + r * cell, cell, cell),
          paint,
        );
      }
    }
  }

  @override
  bool shouldRepaint(_BoardGhostPainter oldDelegate) => false;
}

/// One setting: a name on the left, its choices as pills on the right.
class _OptionRow extends StatelessWidget {
  const _OptionRow({
    required this.label,
    required this.icon,
    required this.options,
  });

  final String label;
  final IconData icon;
  final List<Widget> options;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 8),
    child: Row(
      children: [
        ExcludeSemantics(child: Icon(icon, size: 18, color: muted)),
        const SizedBox(width: 8),
        Text(
          label,
          style: const TextStyle(
            color: muted,
            fontSize: 13,
            fontWeight: FontWeight.w600,
          ),
        ),
        const Spacer(),
        Wrap(spacing: 4, children: options),
      ],
    ),
  );
}

class _Rule extends StatelessWidget {
  const _Rule();

  @override
  Widget build(BuildContext context) =>
      const Divider(height: 1, thickness: 1, color: hairline);
}

/// A choice inside an [_OptionRow]. The selected one is filled; the others
/// are just words, so a row of five does not read as five buttons.
class _Pill extends StatelessWidget {
  const _Pill({
    required this.label,
    required this.selected,
    required this.onTap,
  });

  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    selected: selected,
    child: InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(999),
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 160),
        curve: Curves.easeOut,
        padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 6),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(999),
          color: selected ? brass : Colors.transparent,
        ),
        child: Text(
          label,
          style: TextStyle(
            color: selected ? ground : muted,
            fontSize: 13,
            fontWeight: selected ? FontWeight.w800 : FontWeight.w600,
            fontFeatures: const [FontFeature.tabularFigures()],
          ),
        ),
      ),
    ),
  );
}

class _ResumeCard extends StatelessWidget {
  const _ResumeCard({
    required this.game,
    required this.levelName,
    required this.onResume,
    required this.onDiscard,
  });

  final SavedGame game;
  final String levelName;
  final VoidCallback onResume;
  final VoidCallback onDiscard;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(20, 8, 20, 0),
    child: Container(
      padding: const EdgeInsets.fromLTRB(16, 12, 8, 12),
      decoration: BoxDecoration(
        color: raised,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: brass.withValues(alpha: 0.45)),
      ),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const Text(
                  'Game in progress',
                  style: TextStyle(
                    color: buff,
                    fontSize: 15,
                    fontWeight: FontWeight.w700,
                  ),
                ),
                const SizedBox(height: 3),
                Text(
                  '$levelName · ${game.moveCount} '
                  '${game.moveCount == 1 ? 'move' : 'moves'} in',
                  style: const TextStyle(color: muted, fontSize: 12.5),
                ),
              ],
            ),
          ),
          TextButton(
            onPressed: onDiscard,
            style: TextButton.styleFrom(foregroundColor: muted),
            child: const Text('Discard'),
          ),
          FilledButton(
            onPressed: onResume,
            style: FilledButton.styleFrom(
              backgroundColor: brass,
              foregroundColor: ground,
            ),
            child: const Text('Resume'),
          ),
        ],
      ),
    ),
  );
}

/// The one nudge a brand-new player gets towards the course.
///
/// Shown only until they have played a game or started a lesson, and it is a
/// card rather than a chip because the whole problem it solves is that the
/// course was findable only by somebody already looking for it.
class _LearnCard extends StatelessWidget {
  const _LearnCard({required this.onStart});

  final VoidCallback onStart;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(20, 10, 20, 0),
    child: Material(
      color: raised,
      borderRadius: BorderRadius.circular(12),
      child: InkWell(
        onTap: onStart,
        borderRadius: BorderRadius.circular(12),
        child: Container(
          padding: const EdgeInsets.fromLTRB(16, 14, 12, 14),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(12),
            border: Border.all(color: brass.withValues(alpha: 0.45)),
          ),
          child: Row(
            children: [
              const Icon(Icons.school_outlined, color: brass, size: 22),
              const SizedBox(width: 14),
              const Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      'New to chess?',
                      style: TextStyle(
                        color: buff,
                        fontSize: 15,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                    SizedBox(height: 3),
                    Text(
                      'Learn how every piece moves, one at a time, on a '
                      'board you can touch.',
                      style: TextStyle(
                        color: muted,
                        fontSize: 12.5,
                        height: 1.35,
                      ),
                    ),
                  ],
                ),
              ),
              const Icon(Icons.chevron_right, color: muted),
            ],
          ),
        ),
      ),
    ),
  );
}
