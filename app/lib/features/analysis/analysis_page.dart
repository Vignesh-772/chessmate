import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/settings.dart';
import '../board/chess_board.dart';
import '../puzzles/puzzle.dart';
import '../record/game_review.dart';
import '../engine/engine_adapter.dart';
import '../engine/isolate_engine.dart';
import '../eval/eval.dart';
import '../eval/eval_bar.dart';
import 'game_analyser.dart';
import 'move_quality.dart';

/// Post-game review: every move graded, with the position at each point.
class AnalysisPage extends StatefulWidget {
  const AnalysisPage({
    super.key,
    required this.positions,
    required this.moves,
    required this.sans,
    this.orientation = Side.white,
    this.engine,
    this.gameId,
  });

  /// One longer than [moves]: the position before each move, plus the final one.
  final List<Position> positions;
  final List<NormalMove> moves;
  final List<String> sans;

  /// The side being reviewed. Everything the screen keeps — the mistakes, the
  /// accuracy — is about this player's own moves.
  final Side orientation;
  final EngineAdapter? engine;

  /// The game this is, as history knows it. Null for a position reached some
  /// other way, in which case the review is shown and not filed: a record of
  /// games has to be a record of games, and a number with no game behind it
  /// cannot be looked up again.
  final String? gameId;

  @override
  State<AnalysisPage> createState() => _AnalysisPageState();
}

class _AnalysisPageState extends State<AnalysisPage> {
  late final EngineAdapter _engine = widget.engine ?? IsolateEngine();
  final List<MoveAssessment> _assessments = [];

  double _progress = 0;
  bool _done = false;

  /// Index into [widget.positions]: 0 is the start, N is the final position.
  int _cursor = 0;

  @override
  void initState() {
    super.initState();
    _cursor = widget.positions.length - 1;
    _run();
  }

  Future<void> _run() async {
    final analyser = GameAnalyser(engine: _engine);
    await for (final progress in analyser.analyse(
      positions: widget.positions,
      moves: widget.moves,
      sans: widget.sans,
      into: _assessments,
    )) {
      if (!mounted) return;
      setState(() => _progress = progress.fraction);
    }
    if (!mounted) return;
    setState(() => _done = true);
    await _keepWorstMistakes();
    await _fileReview();
  }

  /// Records how this game went, so a month of them adds up to a record.
  ///
  /// Only ever the reviewed player's own moves — see [GameReview.of]. Filed
  /// here rather than at the end of the game because this is where the engine
  /// has already done the work: running a full sweep on every finished game
  /// would cost a minute of battery for a number nobody had asked to see.
  Future<void> _fileReview() async {
    final id = widget.gameId;
    if (id == null) return;
    final review = GameReview.of(id, _assessments, widget.orientation);
    if (review == null) return;
    await ReviewStore.instance.save(review);
    if (mounted) setState(() => _review = review);
  }

  GameReview? _review;

  /// Files the player's worst moves as puzzles, without being asked.
  ///
  /// "Your mistakes" was permanently empty, and so permanently greyed out: the
  /// only way in was to open review, scrub to a bad move and tap Practise,
  /// which is a thing almost nobody does. The set is meant to be the one place
  /// in the app with no content pipeline — every puzzle a position the player
  /// has already got wrong — and that only works if finishing a game fills it.
  ///
  /// Only the player's own moves, and only the worst few: a bad game should
  /// leave three things to work on, not thirty.
  Future<void> _keepWorstMistakes() async {
    final theirs = [
      for (final a in _assessments)
        if (a.mover == widget.orientation &&
            a.bestMove != null &&
            (a.quality == MoveQuality.blunder ||
                a.quality == MoveQuality.mistake))
          a,
    ]..sort((a, b) => b.centipawnLoss.compareTo(a.centipawnLoss));

    for (final assessment in theirs.take(_keepPerGame)) {
      await PuzzleStore.instance.save(_puzzleFor(assessment));
    }
    if (mounted) setState(() => _kept = theirs.take(_keepPerGame).length);
  }

  /// Few enough that the set stays a to-do list rather than a backlog.
  static const _keepPerGame = 3;

  /// How many were filed from this game, so the screen can say so.
  int _kept = 0;

  Puzzle _puzzleFor(MoveAssessment assessment) => Puzzle(
        name: 'Move ${assessment.moveNumber}',
        theme: '${assessment.quality.label} in your game',
        fen: widget.positions[assessment.ply].fen,
        solution: assessment.bestMove!.uci,
        solutionSan: assessment.bestSan ?? assessment.bestMove!.uci,
        hint: 'You played ${assessment.san} here.',
      );

  MoveAssessment? get _current =>
      _cursor > 0 && _cursor - 1 < _assessments.length
      ? _assessments[_cursor - 1]
      : null;

  /// Keeps the position the player got wrong, with the engine's move as the
  /// answer. This is where the "your mistakes" set comes from: no content
  /// pipeline, and every puzzle is one they have already failed once.
  Future<void> _practise(MoveAssessment assessment) async {
    await PuzzleStore.instance.save(_puzzleFor(assessment));
    if (!mounted) return;
    ScaffoldMessenger.of(context)
        .showSnackBar(const SnackBar(content: Text('Saved to your mistakes')));
  }

  void _goTo(int cursor) =>
      setState(() => _cursor = cursor.clamp(0, widget.positions.length - 1));

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final current = _current;

    // Evaluations are stored from the mover's point of view; the bar wants
    // White's.
    final centipawns = current == null
        ? 0
        : (current.mover == Side.white
              ? current.scoreAfter
              : -current.scoreAfter);
    final eval = Eval.ofScore(
      centipawns: centipawns,
      mateIn: current?.mateInForWhite,
    );

    return Scaffold(
      appBar: AppBar(title: const Text('Game review')),
      body: SafeArea(
        child: Column(
          children: [
            if (!_done)
              LinearProgressIndicator(value: _progress == 0 ? null : _progress),
            if (_done) _Summary(assessments: _assessments, review: _review),
            // Says where they went, so the practice set is somewhere the
            // player knows to look rather than a chip that quietly stops
            // being greyed out.
            if (_kept > 0)
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
                child: Row(
                  children: [
                    Icon(Icons.school_outlined,
                        size: 15, color: theme.colorScheme.onSurfaceVariant),
                    const SizedBox(width: 6),
                    Expanded(
                      child: Text(
                        _kept == 1
                            ? 'Your worst move is saved under Your mistakes.'
                            : 'Your $_kept worst moves are saved under Your '
                                'mistakes.',
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: theme.colorScheme.onSurfaceVariant,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            Expanded(
              flex: 5,
              child: Padding(
                padding: const EdgeInsets.fromLTRB(10, 8, 10, 8),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    EvalBar(
                      eval: eval,
                      orientation: widget.orientation,
                      width: 14,
                      showScore: true,
                    ),
                    const SizedBox(width: 10),
                    Expanded(
                      child: Center(
                        child: AspectRatio(
                          aspectRatio: 1,
                          child: ChessBoard(
                            position: widget.positions[_cursor],
                            orientation: widget.orientation,
                            lastMove: current?.move,
                            palette: Settings.instance.palette,
                            interactive: false,
                            onMove: (_) {},
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
            _Verdict(
              assessment: current,
              analysed: _done,
              onPractise: current != null && current.bestMove != null
                  ? () => _practise(current)
                  : null,
            ),
            Expanded(
              flex: 2,
              child: _AnalysedMoveList(
                assessments: _assessments,
                cursor: _cursor,
                onTap: (ply) => _goTo(ply + 1),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 4, 16, 12),
              child: Row(
                mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                children: [
                  IconButton.filledTonal(
                    tooltip: 'Start',
                    onPressed: _cursor == 0 ? null : () => _goTo(0),
                    icon: const Icon(Icons.first_page),
                  ),
                  IconButton.filledTonal(
                    tooltip: 'Previous move',
                    onPressed: _cursor == 0 ? null : () => _goTo(_cursor - 1),
                    icon: const Icon(Icons.chevron_left),
                  ),
                  Text(
                    '$_cursor / ${widget.positions.length - 1}',
                    style: theme.textTheme.labelLarge,
                  ),
                  IconButton.filledTonal(
                    tooltip: 'Next move',
                    onPressed: _cursor >= widget.positions.length - 1
                        ? null
                        : () => _goTo(_cursor + 1),
                    icon: const Icon(Icons.chevron_right),
                  ),
                  IconButton.filledTonal(
                    tooltip: 'End',
                    onPressed: _cursor >= widget.positions.length - 1
                        ? null
                        : () => _goTo(widget.positions.length - 1),
                    icon: const Icon(Icons.last_page),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

Color qualityColour(MoveQuality quality, ColorScheme scheme) =>
    switch (quality) {
      MoveQuality.best => const Color(0xFF1F8A5C),
      MoveQuality.excellent => const Color(0xFF3E9E76),
      MoveQuality.good => scheme.onSurfaceVariant,
      MoveQuality.inaccuracy => const Color(0xFFC08A2E),
      MoveQuality.mistake => const Color(0xFFD2701F),
      MoveQuality.blunder => const Color(0xFFC0392B),
    };

class _Summary extends StatelessWidget {
  const _Summary({required this.assessments, this.review});

  final List<MoveAssessment> assessments;

  /// The reviewed player's own figures, when this game is one that gets filed.
  final GameReview? review;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    int count(Side side, MoveQuality q) =>
        assessments.where((a) => a.mover == side && a.quality == q).length;

    Widget column(Side side) => Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          side == Side.white ? 'White' : 'Black',
          style: theme.textTheme.labelMedium?.copyWith(
            fontWeight: FontWeight.w700,
          ),
        ),
        const SizedBox(height: 2),
        for (final q in [
          MoveQuality.blunder,
          MoveQuality.mistake,
          MoveQuality.inaccuracy,
        ])
          if (count(side, q) > 0)
            Text(
              '${count(side, q)} ${q.label.toLowerCase()}'
              '${count(side, q) == 1 ? '' : 's'}',
              style: theme.textTheme.bodySmall?.copyWith(
                color: qualityColour(q, theme.colorScheme),
              ),
            ),
        if (count(side, MoveQuality.blunder) == 0 &&
            count(side, MoveQuality.mistake) == 0 &&
            count(side, MoveQuality.inaccuracy) == 0)
          Text(
            'Clean game',
            style: theme.textTheme.bodySmall?.copyWith(
              color: qualityColour(MoveQuality.best, theme.colorScheme),
            ),
          ),
      ],
    );

    return Padding(
      padding: const EdgeInsets.fromLTRB(20, 10, 20, 4),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Expanded(child: column(Side.white)),
          Expanded(child: column(Side.black)),
          // One number for the whole game, for somebody who wants to know how
          // it went without reading six categories. Only ever theirs.
          if (review case final review?)
            Column(
              crossAxisAlignment: CrossAxisAlignment.end,
              children: [
                Text(
                  '${review.accuracy.round()}%',
                  style: theme.textTheme.titleLarge?.copyWith(
                    fontWeight: FontWeight.w700,
                    color: qualityColour(
                      switch (review.accuracy) {
                        >= 85 => MoveQuality.best,
                        >= 70 => MoveQuality.good,
                        >= 55 => MoveQuality.inaccuracy,
                        _ => MoveQuality.mistake,
                      },
                      theme.colorScheme,
                    ),
                  ),
                ),
                Text(
                  'your accuracy',
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                  ),
                ),
              ],
            ),
        ],
      ),
    );
  }
}

class _Verdict extends StatelessWidget {
  const _Verdict({
    required this.assessment,
    required this.analysed,
    this.onPractise,
  });

  final MoveAssessment? assessment;
  final bool analysed;
  final VoidCallback? onPractise;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    if (assessment == null) {
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 8),
        child: Text(
          analysed ? 'Starting position.' : 'Analysing…',
          style: theme.textTheme.bodyMedium?.copyWith(
            color: theme.colorScheme.onSurfaceVariant,
          ),
        ),
      );
    }
    final a = assessment!;
    final colour = qualityColour(a.quality, theme.colorScheme);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 8),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            '${a.moveNumber}${a.mover == Side.white ? '.' : '...'} ${a.san}',
            style: theme.textTheme.titleSmall?.copyWith(
              fontWeight: FontWeight.w700,
            ),
          ),
          const SizedBox(width: 8),
          Text(
            a.quality.label,
            style: theme.textTheme.titleSmall?.copyWith(
              color: colour,
              fontWeight: FontWeight.w600,
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Text(
              a.note ?? '',
              style: theme.textTheme.bodySmall?.copyWith(
                color: theme.colorScheme.onSurfaceVariant,
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class _AnalysedMoveList extends StatelessWidget {
  const _AnalysedMoveList({
    required this.assessments,
    required this.cursor,
    required this.onTap,
  });

  final List<MoveAssessment> assessments;
  final int cursor;
  final ValueChanged<int> onTap;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    if (assessments.isEmpty) {
      return const Center(child: Text('No moves to review.'));
    }

    Widget cell(int ply) {
      if (ply >= assessments.length) return const SizedBox(width: 74);
      final a = assessments[ply];
      final selected = cursor == ply + 1;
      return SizedBox(
        width: 74,
        child: InkWell(
          onTap: () => onTap(ply),
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 3),
            decoration: BoxDecoration(
              color: selected
                  ? theme.colorScheme.primary.withValues(alpha: 0.14)
                  : null,
              borderRadius: BorderRadius.circular(4),
            ),
            child: Text(
              '${a.san}${a.quality.glyph}',
              style: theme.textTheme.bodyMedium?.copyWith(
                color: a.quality.isBad
                    ? qualityColour(a.quality, theme.colorScheme)
                    : null,
                fontWeight: selected ? FontWeight.w700 : FontWeight.w400,
              ),
            ),
          ),
        ),
      );
    }

    final rows = <Widget>[];
    for (var i = 0; i < assessments.length; i += 2) {
      rows.add(
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 1),
          child: Row(
            children: [
              SizedBox(
                width: 32,
                child: Text(
                  '${(i ~/ 2) + 1}.',
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ),
              cell(i),
              cell(i + 1),
            ],
          ),
        ),
      );
    }
    return ListView(children: rows);
  }
}
