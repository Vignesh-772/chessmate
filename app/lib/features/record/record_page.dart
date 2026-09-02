import 'package:flutter/material.dart';

import '../history/history.dart';
import '../home/home_style.dart';
import 'game_review.dart';
import 'player_record.dart';

/// A month of chess, added up.
///
/// The window is the point. A lifetime average answers "how good am I", which
/// barely moves and cannot be acted on; thirty days answers "am I getting
/// better", which is the question somebody opening this screen actually has.
class RecordPage extends StatefulWidget {
  const RecordPage({super.key, this.client, this.now});

  /// The server's copy of the games. Null falls back to this device's own,
  /// which is the whole record for somebody who has never signed in.
  final HistoryClient? client;

  /// Injectable so a test is not at the mercy of the calendar.
  final DateTime Function()? now;

  @override
  State<RecordPage> createState() => _RecordPageState();
}

class _RecordPageState extends State<RecordPage> {
  PlayerRecord? _record;
  bool _loaded = false;

  DateTime get _now => (widget.now ?? DateTime.now)();

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final games = await allGames(client: widget.client) ?? const [];
    await ReviewStore.instance.load(now: _now);
    if (!mounted) return;
    setState(() {
      _record = PlayerRecord.from(
        games,
        reviews: ReviewStore.instance.all,
        now: _now,
      );
      _loaded = true;
    });
  }

  @override
  Widget build(BuildContext context) => Scaffold(
        backgroundColor: ground,
        appBar: AppBar(
          backgroundColor: ground,
          foregroundColor: buff,
          elevation: 0,
          title: const Text('Your record'),
        ),
        body: SafeArea(top: false, child: _body()),
      );

  Widget _body() {
    if (!_loaded) {
      return const Center(child: CircularProgressIndicator(color: brass));
    }
    final record = _record!;
    if (record.isEmpty) {
      return const Center(
        child: Padding(
          padding: EdgeInsets.symmetric(horizontal: 40),
          child: Text(
            'Nothing in the last 30 days.\n\nPlay a few games and this fills '
            'in — how you do with each colour, how your games end, and how '
            'accurately you played the ones you reviewed.',
            textAlign: TextAlign.center,
            style: TextStyle(color: muted, height: 1.5),
          ),
        ),
      );
    }

    return RefreshIndicator(
      color: brass,
      backgroundColor: raised,
      onRefresh: _load,
      child: ListView(
        padding: const EdgeInsets.fromLTRB(20, 12, 20, 32),
        children: [
          _Headline(record: record),
          const SizedBox(height: 18),
          _Score(record: record),
          const SizedBox(height: 22),
          const Eyebrow('By colour'),
          const SizedBox(height: 8),
          _Row(label: 'As White', tally: record.asWhite),
          _Row(label: 'As Black', tally: record.asBlack),
          if (record.byKind.length > 1) ...[
            const SizedBox(height: 18),
            const Eyebrow('Where'),
            const SizedBox(height: 8),
            for (final kind in const ['online', 'computer', 'hot_seat'])
              if (record.byKind[kind] case final tally?)
                _Row(label: _kindName(kind), tally: tally),
          ],
          const SizedBox(height: 18),
          const Eyebrow('How they end'),
          const SizedBox(height: 8),
          for (final (termination, count) in record.terminations.take(4))
            _Line(
              label: _terminationName(termination),
              value: '$count',
            ),
          const SizedBox(height: 18),
          const Eyebrow('Play'),
          const SizedBox(height: 8),
          _Line(label: 'Average length', value: '${record.averageMoves} moves'),
          if (record.bestRun > 1)
            _Line(label: 'Best run', value: '${record.bestRun} wins'),
          const SizedBox(height: 18),
          const Eyebrow('Accuracy'),
          const SizedBox(height: 8),
          if (record.accuracy case final accuracy?) ...[
            _Line(
              label: 'Reviewed games',
              value: '${record.reviewed} of ${record.overall.played}',
            ),
            _Line(
              label: 'Your accuracy',
              value: '${accuracy.round()}%',
              strong: true,
            ),
            if (record.blunders > 0)
              _Line(label: 'Blunders', value: '${record.blunders}'),
          ] else
            const Text(
              'Review a finished game and its accuracy turns up here. Nothing '
              'is measured until you ask for it — a full engine sweep of every '
              'game you play would cost more battery than it is worth.',
              style: TextStyle(color: muted, fontSize: 12.5, height: 1.45),
            ),
        ],
      ),
    );
  }

  static String _kindName(String kind) => switch (kind) {
        'online' => 'Online',
        'hot_seat' => 'Two players',
        _ => 'Computer',
      };

  static String _terminationName(String termination) => switch (termination) {
        'checkmate' => 'Checkmate',
        'resignation' => 'Resignation',
        'timeout' => 'On the clock',
        'stalemate' => 'Stalemate',
        'insufficient_material' => 'Insufficient material',
        'agreement' => 'Agreed draw',
        'abandoned' => 'Abandoned',
        'seventy_five_move_rule' => '75-move rule',
        'fivefold_repetition' => 'Repetition',
        _ => termination,
      };
}

/// The one observation worth making, or the plain count when there is none.
class _Headline extends StatelessWidget {
  const _Headline({required this.record});

  final PlayerRecord record;

  @override
  Widget build(BuildContext context) {
    final headline = record.headline;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          '${record.overall.played} '
          '${record.overall.played == 1 ? 'game' : 'games'} in 30 days',
          style: const TextStyle(
            color: buff,
            fontSize: 20,
            fontWeight: FontWeight.w700,
          ),
        ),
        if (headline != null) ...[
          const SizedBox(height: 6),
          Text(
            headline,
            style: const TextStyle(color: brass, fontSize: 13, height: 1.45),
          ),
        ],
      ],
    );
  }
}

/// Won, drawn and lost as one bar, because the shape says it faster than three
/// numbers do.
class _Score extends StatelessWidget {
  const _Score({required this.record});

  final PlayerRecord record;

  static const _win = Color(0xFF4FA97B);
  static const _loss = Color(0xFFC0563F);

  @override
  Widget build(BuildContext context) {
    final tally = record.overall;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        ClipRRect(
          borderRadius: BorderRadius.circular(4),
          child: SizedBox(
            height: 8,
            child: Row(
              children: [
                if (tally.wins > 0)
                  Expanded(flex: tally.wins, child: const ColoredBox(color: _win)),
                if (tally.draws > 0)
                  Expanded(flex: tally.draws, child: const ColoredBox(color: muted)),
                if (tally.losses > 0)
                  Expanded(flex: tally.losses, child: const ColoredBox(color: _loss)),
              ],
            ),
          ),
        ),
        const SizedBox(height: 8),
        Row(
          children: [
            Text(tally.line, style: const TextStyle(color: buff, fontSize: 13)),
            const Spacer(),
            Text(
              '${(tally.score * 100).round()}% score',
              style: const TextStyle(color: brass, fontSize: 13),
            ),
          ],
        ),
      ],
    );
  }
}

class _Row extends StatelessWidget {
  const _Row({required this.label, required this.tally});

  final String label;
  final Tally tally;

  @override
  Widget build(BuildContext context) => _Line(
        label: label,
        value: tally.played == 0
            ? '—'
            : '${tally.line}   ${(tally.score * 100).round()}%',
      );
}

class _Line extends StatelessWidget {
  const _Line({required this.label, required this.value, this.strong = false});

  final String label;
  final String value;
  final bool strong;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 5),
        child: Row(
          children: [
            Expanded(
              child: Text(label, style: const TextStyle(color: muted, fontSize: 13)),
            ),
            Text(
              value,
              style: TextStyle(
                color: strong ? brass : buff,
                fontSize: 13,
                fontWeight: strong ? FontWeight.w700 : FontWeight.w400,
              ),
            ),
          ],
        ),
      );
}
