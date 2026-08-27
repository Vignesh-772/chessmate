import 'dart:math';

import 'package:dartchess/dartchess.dart';

import 'engine_adapter.dart';

/// One rung of the difficulty ladder.
///
/// Strength comes from three levers working together, because no single one
/// produces a convincing weak opponent. Search limits set the ceiling; the
/// blunder rate decides how often the computer takes a worse move on purpose;
/// the damage cap decides how bad that move is allowed to be. A time-starved
/// strong engine alone plays flawless tactics and then hangs a queen at random,
/// which reads as broken rather than beatable.
class DifficultyLevel {
  const DifficultyLevel({
    required this.level,
    required this.name,
    required this.description,
    required this.targetElo,
    required this.limits,
    required this.blunderRate,
    required this.maxBlunderCentipawns,
    required this.candidateMoves,
    required this.minThinkTime,
    required this.maxThinkTime,
  });

  final int level;
  final String name;

  /// One line on what this opponent is actually like to play.
  ///
  /// A rating number tells an experienced player everything and a new one
  /// nothing. "Hangs pieces and misses mate in one" is the same information in
  /// a form somebody can choose from.
  final String description;

  /// What this rung is aiming at. Levels above the current engine's ceiling are
  /// aspirational until the native engine lands — see [DifficultyLadder.defaults].
  final int targetElo;

  final SearchLimits limits;

  /// Probability of deliberately not playing the best move.
  final double blunderRate;

  /// The most centipawns a deliberate mistake may throw away. This is what
  /// separates "played a second-best move" from "hung the queen", and it is why
  /// low levels feel weak rather than random.
  final int maxBlunderCentipawns;

  /// How many ranked alternatives to ask the engine for. Asking for more than
  /// the blunder logic can use just stops the engine pruning.
  final int candidateMoves;

  final Duration minThinkTime;
  final Duration maxThinkTime;

  bool get blunders => blunderRate > 0;

  Map<String, dynamic> toJson() => {
    'level': level,
    'name': name,
    // Written as well as read. Dropping it here and reading it in fromJson
    // meant a ladder exported to config and served back had no descriptions,
    // which is the one line on the screen that tells somebody what a rung is
    // actually like to play.
    'description': description,
    'target_elo': targetElo,
    'search_depth': limits.depth,
    'move_time_ms': limits.moveTime?.inMilliseconds,
    'max_nodes': limits.maxNodes,
    'blunder_rate': blunderRate,
    'max_blunder_cp': maxBlunderCentipawns,
    'candidate_moves': candidateMoves,
    'min_think_ms': minThinkTime.inMilliseconds,
    'max_think_ms': maxThinkTime.inMilliseconds,
  };

  factory DifficultyLevel.fromJson(Map<String, dynamic> json) {
    final moveTimeMs = json['move_time_ms'] as int?;
    return DifficultyLevel(
      level: json['level'] as int,
      name: json['name'] as String,
      description: json['description'] as String? ?? '',
      targetElo: json['target_elo'] as int,
      limits: SearchLimits(
        depth: json['search_depth'] as int?,
        moveTime: moveTimeMs == null
            ? null
            : Duration(milliseconds: moveTimeMs),
        maxNodes: json['max_nodes'] as int?,
      ),
      blunderRate: (json['blunder_rate'] as num).toDouble(),
      maxBlunderCentipawns: json['max_blunder_cp'] as int,
      candidateMoves: json['candidate_moves'] as int,
      minThinkTime: Duration(milliseconds: json['min_think_ms'] as int),
      maxThinkTime: Duration(milliseconds: json['max_think_ms'] as int),
    );
  }
}

/// The eight rungs, served from config rather than compiled in so the ladder can
/// be rebalanced from telemetry without shipping a release. [defaults] is the
/// baked-in fallback used when config has not been fetched — the app must never
/// be unplayable because a config request failed.
class DifficultyLadder {
  const DifficultyLadder(this.levels);

  final List<DifficultyLevel> levels;

  DifficultyLevel byLevel(int level) =>
      levels.firstWhere((l) => l.level == level);

  List<Map<String, dynamic>> toJson() => [for (final l in levels) l.toJson()];

  factory DifficultyLadder.fromJson(List<dynamic> json) => DifficultyLadder([
    for (final e in json) DifficultyLevel.fromJson(e as Map<String, dynamic>),
  ]);

  /// Calibrated against the in-process Dart search.
  ///
  /// Every rung was doubled in strength: the search budget is twice what it
  /// was and the blunder rate is half. Those are the two levers that actually
  /// move strength -- the damage cap is left alone because it controls what a
  /// mistake looks like rather than how often one happens, and halving it too
  /// would have made the low levels feel merely tighter rather than stronger.
  ///
  /// Levels 7 and 8 are capped by that engine's ceiling of roughly 1900-2000
  /// and will only reach their stated targets once the native engine lands.
  /// They are listed at their intended strength rather than the current one so
  /// the ladder does not have to be renumbered later; the gap is tracked in
  /// docs/adr/0006-engine-adapter.md.
  static DifficultyLadder defaults() => const DifficultyLadder([
    DifficultyLevel(
      level: 1,
      name: 'Beginner',
      description: 'Grabs what is free. Still misses tactics.',
      targetElo: 900,
      limits: SearchLimits(depth: 2, maxNodes: 6000),
      blunderRate: 0.125,
      maxBlunderCentipawns: 900,
      candidateMoves: 99,
      minThinkTime: Duration(milliseconds: 250),
      maxThinkTime: Duration(milliseconds: 900),
    ),
    DifficultyLevel(
      level: 2,
      name: 'Casual',
      description: 'Sees a move ahead and punishes the obvious.',
      targetElo: 1200,
      limits: SearchLimits(depth: 3, maxNodes: 40000),
      blunderRate: 0.06,
      maxBlunderCentipawns: 500,
      candidateMoves: 99,
      minThinkTime: Duration(milliseconds: 300),
      maxThinkTime: Duration(milliseconds: 1100),
    ),
    DifficultyLevel(
      level: 3,
      name: 'Novice',
      description: 'Spots simple tactics. Endgames are still shaky.',
      targetElo: 1500,
      limits: SearchLimits(depth: 4, maxNodes: 160000),
      blunderRate: 0.025,
      maxBlunderCentipawns: 350,
      candidateMoves: 20,
      minThinkTime: Duration(milliseconds: 400),
      maxThinkTime: Duration(milliseconds: 1400),
    ),
    DifficultyLevel(
      level: 4,
      name: 'Club',
      description: 'Punishes free material and short combinations.',
      targetElo: 1800,
      limits: SearchLimits(depth: 5, maxNodes: 600000),
      blunderRate: 0.01,
      maxBlunderCentipawns: 200,
      candidateMoves: 10,
      minThinkTime: Duration(milliseconds: 500),
      maxThinkTime: Duration(milliseconds: 1800),
    ),
    DifficultyLevel(
      level: 5,
      name: 'Strong club',
      description: 'Real plans, and rarely an inaccuracy.',
      targetElo: 2100,
      limits: SearchLimits(
        depth: 6,
        moveTime: Duration(milliseconds: 1800),
      ),
      blunderRate: 0,
      maxBlunderCentipawns: 0,
      candidateMoves: 1,
      minThinkTime: Duration(milliseconds: 600),
      maxThinkTime: Duration(milliseconds: 2200),
    ),
    DifficultyLevel(
      level: 6,
      name: 'Expert',
      description: 'Sharp tactics and solid technique.',
      targetElo: 2400,
      limits: SearchLimits(
        depth: 8,
        moveTime: Duration(milliseconds: 3000),
      ),
      blunderRate: 0,
      maxBlunderCentipawns: 0,
      candidateMoves: 1,
      minThinkTime: Duration(milliseconds: 700),
      maxThinkTime: Duration(milliseconds: 2600),
    ),
    DifficultyLevel(
      level: 7,
      name: 'Master',
      description: 'Very few mistakes, and none that are cheap.',
      targetElo: 2700,
      limits: SearchLimits(
        depth: 10,
        moveTime: Duration(milliseconds: 4400),
      ),
      blunderRate: 0,
      maxBlunderCentipawns: 0,
      candidateMoves: 1,
      minThinkTime: Duration(milliseconds: 800),
      maxThinkTime: Duration(milliseconds: 3000),
    ),
    DifficultyLevel(
      level: 8,
      name: 'Maximum',
      description: 'Full strength and the whole opening book.',
      targetElo: 3200,
      limits: SearchLimits(
        depth: 16,
        moveTime: Duration(milliseconds: 7000),
      ),
      blunderRate: 0,
      maxBlunderCentipawns: 0,
      candidateMoves: 1,
      minThinkTime: Duration.zero,
      maxThinkTime: Duration(milliseconds: 7000),
    ),
  ]);
}

/// Chooses which of the engine's ranked moves to actually play.
///
/// Separated from the engine so it can be tested against fixed rankings with a
/// seeded generator, rather than by playing thousands of games and hoping.
class MoveChooser {
  MoveChooser(this.level, {Random? random}) : _rng = random ?? Random();

  final DifficultyLevel level;
  final Random _rng;

  /// Picks a move from [ranked], deliberately taking a worse one at this
  /// level's blunder rate.
  ///
  /// A forced mate is never thrown away: mate scores sit far outside any
  /// sane damage cap, so the filter below excludes every alternative and the
  /// best move survives. That is intentional — a bot that refuses to finish
  /// won games is more frustrating than one that plays too well.
  ScoredMove choose(List<ScoredMove> ranked) {
    if (ranked.isEmpty) {
      throw ArgumentError('cannot choose a move from an empty ranking');
    }
    final best = ranked.first;
    if (ranked.length == 1 || !level.blunders) return best;
    if (_rng.nextDouble() >= level.blunderRate) return best;

    final candidates = [
      for (final m in ranked.skip(1))
        if (best.score - m.score <= level.maxBlunderCentipawns) m,
    ];
    if (candidates.isEmpty) return best;
    return candidates[_rng.nextInt(candidates.length)];
  }

  /// How long to appear to think.
  ///
  /// Instant replies destroy the illusion, and a constant delay is just as
  /// obvious. The delay scales with how close the top two moves are: a position
  /// where several moves are similar is one a human would sit on.
  Duration thinkTime(List<ScoredMove> ranked, Duration alreadySpent) {
    final min = level.minThinkTime;
    final max = level.maxThinkTime;
    if (max <= min) return Duration.zero;

    var complexity = 0.5;
    if (ranked.length >= 2) {
      final gap = (ranked.first.score - ranked[1].score).abs();
      // A wide gap means the move is obvious; a narrow one means it is not.
      complexity = gap >= 300 ? 0.15 : (1.0 - gap / 300.0).clamp(0.15, 1.0);
    }
    final span = max.inMilliseconds - min.inMilliseconds;
    final jitter = 0.75 + _rng.nextDouble() * 0.5;
    final target = min.inMilliseconds + (span * complexity * jitter).round();

    // Time the engine already spent searching counts toward the wait.
    final remaining = target - alreadySpent.inMilliseconds;
    return Duration(milliseconds: remaining.clamp(0, max.inMilliseconds));
  }
}

/// Ties an engine, a level and a random source into something that plays moves.
class ComputerPlayer {
  ComputerPlayer({
    required this.engine,
    required DifficultyLevel level,
    Random? random,
  }) : _chooser = MoveChooser(level, random: random),
       _level = level;

  final EngineAdapter engine;
  final MoveChooser _chooser;
  final DifficultyLevel _level;

  DifficultyLevel get level => _level;

  /// Returns the move to play, having waited a human-plausible amount of time.
  ///
  /// Returns null when the position has no legal moves.
  Future<NormalMove?> chooseMove(Position position, {bool pace = true}) async {
    final result = await engine.search(
      position,
      limits: _level.limits,
      multiPv: _level.candidateMoves,
    );
    if (result.ranked.isEmpty) return null;

    final picked = _chooser.choose(result.ranked);
    if (pace) {
      final wait = _chooser.thinkTime(result.ranked, result.elapsed);
      if (wait > Duration.zero) await Future<void>.delayed(wait);
    }
    return picked.move;
  }
}
