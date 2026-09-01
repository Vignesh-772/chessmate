import '../history/history.dart';
import 'game_review.dart';

/// One line of a breakdown: how a set of games went.
class Tally {
  const Tally({this.wins = 0, this.draws = 0, this.losses = 0});

  final int wins;
  final int draws;
  final int losses;

  int get played => wins + draws + losses;

  /// Draws count a half, the way a chess score always has. A player who draws
  /// every game has scored 50%, not 0%.
  double get score => played == 0 ? 0 : (wins + draws / 2) / played;

  Tally plus(String outcome) => switch (outcome) {
        'win' => Tally(wins: wins + 1, draws: draws, losses: losses),
        'loss' => Tally(wins: wins, draws: draws, losses: losses + 1),
        _ => Tally(wins: wins, draws: draws + 1, losses: losses),
      };

  /// `12W · 3D · 7L`.
  String get line => '${wins}W · ${draws}D · ${losses}L';
}

/// What a player has actually been doing, over a window of time.
///
/// Built from the games themselves rather than kept as a running counter. A
/// counter drifts the first time a game is deleted, synced twice or recorded
/// from two devices, and there is no way to notice that it has; recomputing
/// from the list is cheap at these sizes and cannot disagree with the list it
/// is derived from.
class PlayerRecord {
  const PlayerRecord({
    required this.since,
    required this.overall,
    required this.asWhite,
    required this.asBlack,
    required this.byKind,
    required this.currentStreak,
    required this.bestRun,
    required this.averageMoves,
    required this.accuracy,
    required this.reviewed,
    required this.blunders,
    required this.terminations,
  });

  /// The start of the window this covers.
  final DateTime since;

  final Tally overall;
  final Tally asWhite;
  final Tally asBlack;

  /// Keyed by `HistoryEntry.kind`: online, computer, hot_seat.
  final Map<String, Tally> byKind;

  /// Positive for a run of wins, negative for a run of losses, zero if the
  /// most recent game was a draw or there are no games.
  final int currentStreak;

  /// The longest run of wins in the window.
  final int bestRun;

  final int averageMoves;

  /// Mean accuracy across reviewed games, weighted by how many moves each
  /// contributed — a forty-move game says more about how you play than a
  /// four-move one. Null when nothing in the window has been reviewed.
  final double? accuracy;

  /// How many games in the window have been reviewed, so the screen can say
  /// what the accuracy is actually based on.
  final int reviewed;

  /// Blunders across those reviewed games.
  final int blunders;

  /// How games ended, most common first.
  final List<(String, int)> terminations;

  bool get isEmpty => overall.played == 0;

  /// The single most useful sentence about the window, or null when there is
  /// not enough to say anything honest.
  ///
  /// Deliberately one observation rather than a paragraph of them: a screen
  /// that lists eight things a player could work on is a screen that gets
  /// closed.
  String? get headline {
    if (overall.played < 3) return null;
    if (asWhite.played >= 3 &&
        asBlack.played >= 3 &&
        (asWhite.score - asBlack.score).abs() >= 0.2) {
      final better = asWhite.score > asBlack.score;
      return better
          ? 'You score much better with White. Black is where the work is.'
          : 'You score much better with Black — unusual, and worth a look at '
              'how you open as White.';
    }
    if (terminations.isNotEmpty && terminations.first.$1 == 'timeout') {
      return 'More of your games end on the clock than any other way. A '
          'slower time control may suit you.';
    }
    if (accuracy case final value? when reviewed >= 3) {
      if (value >= 85) {
        return 'Your accuracy is high. Losses are coming from a handful of '
            'moves rather than from steady drift.';
      }
      if (value < 65) {
        return 'Accuracy around ${value.round()}%. The mistakes you have '
            'saved are the fastest way to move that.';
      }
    }
    if (currentStreak >= 3) return 'You are on a run of $currentStreak wins.';
    if (currentStreak <= -3) {
      return 'A run of ${-currentStreak} losses. Dropping a level for a game '
          'or two is not a retreat.';
    }
    return null;
  }

  /// Everything in [games] played within [window] of [now].
  ///
  /// [reviews] supplies accuracy where a game has been reviewed; games that
  /// have not been are simply absent from that part of the record rather than
  /// counted as zero, which would make reviewing a game look like it lowered
  /// your accuracy.
  static PlayerRecord from(
    List<HistoryEntry> games, {
    List<GameReview> reviews = const [],
    DateTime? now,
    Duration window = ReviewStore.window,
    Set<String>? kinds,
  }) {
    final at = now ?? DateTime.now();
    final since = at.subtract(window);
    final recent = [
      for (final g in games)
        if (g.playedAt.isAfter(since) && (kinds == null || kinds.contains(g.kind)))
          g,
    ]..sort((a, b) => b.playedAt.compareTo(a.playedAt));

    var overall = const Tally();
    var white = const Tally();
    var black = const Tally();
    final byKind = <String, Tally>{};
    final terminations = <String, int>{};
    var plies = 0;

    for (final g in recent) {
      overall = overall.plus(g.outcome);
      if (g.playedWhite) {
        white = white.plus(g.outcome);
      } else {
        black = black.plus(g.outcome);
      }
      byKind[g.kind] = (byKind[g.kind] ?? const Tally()).plus(g.outcome);
      if (g.termination.isNotEmpty) {
        terminations[g.termination] = (terminations[g.termination] ?? 0) + 1;
      }
      plies += g.plyCount;
    }

    // Streaks read from the newest game backwards, which is the direction the
    // player thinks about them.
    var current = 0;
    for (final g in recent) {
      if (g.outcome == 'win' && current >= 0) {
        current++;
      } else if (g.outcome == 'loss' && current <= 0) {
        current--;
      } else {
        break;
      }
    }

    var best = 0;
    var run = 0;
    for (final g in recent.reversed) {
      run = g.outcome == 'win' ? run + 1 : 0;
      if (run > best) best = run;
    }

    final ids = {for (final g in recent) g.id};
    final relevant = [for (final r in reviews) if (ids.contains(r.gameId)) r];
    double? accuracy;
    var blunders = 0;
    if (relevant.isNotEmpty) {
      var weighted = 0.0;
      var moves = 0;
      for (final r in relevant) {
        weighted += r.accuracy * r.moves;
        moves += r.moves;
        blunders += r.blunders;
      }
      if (moves > 0) accuracy = weighted / moves;
    }

    final ordered = terminations.entries.toList()
      ..sort((a, b) => b.value.compareTo(a.value));

    return PlayerRecord(
      since: since,
      overall: overall,
      asWhite: white,
      asBlack: black,
      byKind: byKind,
      currentStreak: current,
      bestRun: best,
      averageMoves:
          recent.isEmpty ? 0 : ((plies / recent.length) / 2).round(),
      accuracy: accuracy,
      reviewed: relevant.length,
      blunders: blunders,
      terminations: [for (final e in ordered) (e.key, e.value)],
    );
  }
}
