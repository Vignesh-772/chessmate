import 'dart:convert';

import 'package:dartchess/dartchess.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../analysis/game_analyser.dart';
import '../analysis/move_quality.dart';

/// What a review found out about one player's half of one game.
///
/// Kept separately from the game itself because it is derived: a game is a
/// fact, an accuracy is an opinion produced by a particular engine at a
/// particular search depth. Storing it beside the moves would invite the two
/// to be trusted equally.
class GameReview {
  const GameReview({
    required this.gameId,
    required this.accuracy,
    required this.blunders,
    required this.mistakes,
    required this.inaccuracies,
    required this.moves,
    required this.reviewedAt,
  });

  /// The id of the game this describes, as history knows it.
  final String gameId;

  /// 0..100, for the player whose game it was.
  final double accuracy;

  final int blunders;
  final int mistakes;
  final int inaccuracies;

  /// How many of the player's own moves were graded, so an average across
  /// games can weight a long game more than a four-move disaster.
  final int moves;

  final DateTime reviewedAt;

  /// The player's own half of a reviewed game.
  ///
  /// [player] is the side the review was run for. Only their moves count:
  /// averaging in the opponent's blunders would make a game against somebody
  /// having a bad day look like a good game by you.
  static GameReview? of(
    String gameId,
    List<MoveAssessment> assessments,
    Side player, {
    DateTime? at,
  }) {
    final theirs = [for (final a in assessments) if (a.mover == player) a];
    if (theirs.isEmpty) return null;

    var total = 0.0;
    for (final a in theirs) {
      total += moveAccuracy(scoreBefore: a.scoreBefore, scoreAfter: a.scoreAfter);
    }

    int count(MoveQuality q) => theirs.where((a) => a.quality == q).length;

    return GameReview(
      gameId: gameId,
      accuracy: total / theirs.length,
      blunders: count(MoveQuality.blunder),
      mistakes: count(MoveQuality.mistake),
      inaccuracies: count(MoveQuality.inaccuracy),
      moves: theirs.length,
      reviewedAt: at ?? DateTime.now(),
    );
  }

  Map<String, dynamic> toJson() => {
        'game_id': gameId,
        'accuracy': accuracy,
        'blunders': blunders,
        'mistakes': mistakes,
        'inaccuracies': inaccuracies,
        'moves': moves,
        'reviewed_at': reviewedAt.toUtc().toIso8601String(),
      };

  factory GameReview.fromJson(Map<String, dynamic> json) => GameReview(
        gameId: json['game_id'] as String,
        accuracy: (json['accuracy'] as num?)?.toDouble() ?? 0,
        blunders: json['blunders'] as int? ?? 0,
        mistakes: json['mistakes'] as int? ?? 0,
        inaccuracies: json['inaccuracies'] as int? ?? 0,
        moves: json['moves'] as int? ?? 0,
        reviewedAt:
            DateTime.tryParse(json['reviewed_at'] as String? ?? '')?.toLocal() ??
                DateTime.now(),
      );
}

/// Every review this device has run, kept for a month.
///
/// A month rather than forever, and this is the whole point of the window: a
/// record that averages in how you played six months ago answers "how good are
/// you" when the question somebody actually has is "am I getting better". The
/// old rows are not interesting enough to keep a growing file for.
class ReviewStore {
  ReviewStore._();

  static final ReviewStore instance = ReviewStore._();

  static const _key = 'game_reviews';

  /// How far back a record looks. Also how long a review is kept.
  static const window = Duration(days: 30);

  Map<String, GameReview> _reviews = {};
  bool _loaded = false;

  /// Newest first.
  List<GameReview> get all =>
      _reviews.values.toList()
        ..sort((a, b) => b.reviewedAt.compareTo(a.reviewedAt));

  GameReview? forGame(String gameId) => _reviews[gameId];

  Future<void> load({DateTime? now}) async {
    if (_loaded) return;
    try {
      final prefs = await SharedPreferences.getInstance();
      final raw = prefs.getString(_key);
      if (raw != null) {
        _reviews = {
          for (final entry in jsonDecode(raw) as List<dynamic>)
            (entry as Map<String, dynamic>)['game_id'] as String:
                GameReview.fromJson(entry),
        };
      }
    } on Object {
      // A file we cannot read is worse than none: a corrupt record must not
      // stop somebody opening their own games.
      _reviews = {};
    }
    _loaded = true;
    await _prune(now: now);
  }

  /// Files a review, replacing any earlier one for the same game.
  ///
  /// Re-reviewing is not an error — a deeper search gives a different answer,
  /// and the newest one is the one to keep.
  Future<void> save(GameReview review, {DateTime? now}) async {
    await load(now: now);
    _reviews[review.gameId] = review;
    await _prune(now: now);
  }

  Future<void> _prune({DateTime? now}) async {
    final cutoff = (now ?? DateTime.now()).subtract(window);
    _reviews.removeWhere((_, r) => r.reviewedAt.isBefore(cutoff));
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(
      _key,
      jsonEncode([for (final r in _reviews.values) r.toJson()]),
    );
  }

  Future<void> clear() async {
    _reviews = {};
    final prefs = await SharedPreferences.getInstance();
    await prefs.remove(_key);
  }

  /// For tests.
  void resetForTesting() {
    _reviews = {};
    _loaded = false;
  }
}
