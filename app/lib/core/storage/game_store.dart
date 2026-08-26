import 'dart:convert';

import 'package:shared_preferences/shared_preferences.dart';

/// A game that was left unfinished, so it can be picked up again.
class SavedGame {
  const SavedGame({
    required this.level,
    required this.playedWhite,
    required this.moves,
    required this.savedAt,
  });

  final int level;
  final bool playedWhite;

  /// UCI, in order. The position is derived from these rather than stored:
  /// a FEN alongside a move list is two things that can disagree.
  final List<String> moves;
  final DateTime savedAt;

  Map<String, dynamic> toJson() => {
        'level': level,
        'played_white': playedWhite,
        'moves': moves.join(' '),
        'saved_at': savedAt.toIso8601String(),
      };

  factory SavedGame.fromJson(Map<String, dynamic> json) => SavedGame(
        level: json['level'] as int? ?? 1,
        playedWhite: json['played_white'] as bool? ?? true,
        moves: (json['moves'] as String? ?? '')
            .split(' ')
            .where((m) => m.isNotEmpty)
            .toList(),
        savedAt:
            DateTime.tryParse(json['saved_at'] as String? ?? '') ?? DateTime.now(),
      );

  int get moveCount => (moves.length + 1) ~/ 2;
}

/// A finished offline game, kept locally and uploaded when there is an account
/// to attach it to.
class LocalGame {
  const LocalGame({
    required this.id,
    required this.opponent,
    required this.level,
    required this.outcome,
    required this.termination,
    required this.moves,
    required this.playedWhite,
    required this.playedAt,
    this.synced = false,
  });

  /// Chosen on this device so an upload can be retried without creating a
  /// second copy on the server.
  final String id;

  /// "computer" | "hot_seat".
  final String opponent;
  final int? level;

  /// From this player's point of view: "win" | "loss" | "draw".
  final String outcome;
  final String termination;
  final List<String> moves;
  final bool playedWhite;
  final DateTime playedAt;
  final bool synced;

  int get plyCount => moves.length;
  int get moveCount => (moves.length + 1) ~/ 2;

  LocalGame markSynced() => LocalGame(
        id: id,
        opponent: opponent,
        level: level,
        outcome: outcome,
        termination: termination,
        moves: moves,
        playedWhite: playedWhite,
        playedAt: playedAt,
        synced: true,
      );

  Map<String, dynamic> toJson() => {
        'id': id,
        'opponent': opponent,
        'level': level,
        'outcome': outcome,
        'termination': termination,
        'moves': moves.join(' '),
        'ply_count': plyCount,
        'played_white': playedWhite,
        'played_at': playedAt.toUtc().toIso8601String(),
        'synced': synced,
      };

  /// What the sync endpoint accepts. `synced` is local bookkeeping and has no
  /// business on the wire.
  Map<String, dynamic> toWire() => {
        'id': id,
        'opponent': opponent,
        'level': level,
        'outcome': outcome,
        'termination': termination,
        'moves': moves.join(' '),
        'ply_count': plyCount,
        'played_white': playedWhite,
        'played_at': playedAt.toUtc().toIso8601String(),
      };

  factory LocalGame.fromJson(Map<String, dynamic> json) => LocalGame(
        id: json['id'] as String,
        opponent: json['opponent'] as String? ?? 'computer',
        level: json['level'] as int?,
        outcome: json['outcome'] as String? ?? 'draw',
        termination: json['termination'] as String? ?? '',
        moves: (json['moves'] as String? ?? '')
            .split(' ')
            .where((m) => m.isNotEmpty)
            .toList(),
        playedWhite: json['played_white'] as bool? ?? true,
        playedAt:
            DateTime.tryParse(json['played_at'] as String? ?? '')?.toLocal() ??
                DateTime.now(),
        synced: json['synced'] as bool? ?? false,
      );
}

/// Games kept on this device: the one in progress, and the ones finished.
///
/// Local storage is the source of truth for offline play. The server copy
/// exists so a new phone still has the history, not so this one can be empty.
class GameStore {
  GameStore._();

  static final GameStore instance = GameStore._();

  static const _inProgressKey = 'game_in_progress';
  static const _finishedKey = 'games_finished';

  /// Enough to be a history, few enough that the whole list can be decoded on
  /// every write without anybody noticing.
  static const _maxFinished = 200;

  SavedGame? _inProgress;
  List<LocalGame> _finished = const [];
  bool _loaded = false;

  SavedGame? get inProgress => _inProgress;
  List<LocalGame> get finished => _finished;
  List<LocalGame> get unsynced =>
      [for (final g in _finished) if (!g.synced) g];

  Future<void> load() async {
    if (_loaded) return;
    final prefs = await SharedPreferences.getInstance();

    final raw = prefs.getString(_inProgressKey);
    if (raw != null) {
      try {
        _inProgress =
            SavedGame.fromJson(jsonDecode(raw) as Map<String, dynamic>);
      } on Object {
        // A saved game we cannot read is worse than none: drop it rather than
        // failing to start.
        await prefs.remove(_inProgressKey);
      }
    }

    final list = prefs.getString(_finishedKey);
    if (list != null) {
      try {
        _finished = [
          for (final g in jsonDecode(list) as List<dynamic>)
            LocalGame.fromJson(g as Map<String, dynamic>),
        ];
      } on Object {
        await prefs.remove(_finishedKey);
      }
    }
    _loaded = true;
  }

  /// Records the game in progress. Called after every move, which is what makes
  /// killing the app mid-game survivable.
  Future<void> saveInProgress(SavedGame game) async {
    _inProgress = game;
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(_inProgressKey, jsonEncode(game.toJson()));
  }

  Future<void> clearInProgress() async {
    _inProgress = null;
    final prefs = await SharedPreferences.getInstance();
    await prefs.remove(_inProgressKey);
  }

  /// Files a finished game and forgets the one in progress, in that order.
  Future<void> recordFinished(LocalGame game) async {
    _finished = [game, ..._finished].take(_maxFinished).toList();
    await _writeFinished();
    await clearInProgress();
  }

  Future<void> markSynced(Iterable<String> ids) async {
    final done = ids.toSet();
    if (done.isEmpty) return;
    _finished = [
      for (final g in _finished) if (done.contains(g.id)) g.markSynced() else g,
    ];
    await _writeFinished();
  }

  Future<void> _writeFinished() async {
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(
      _finishedKey,
      jsonEncode([for (final g in _finished) g.toJson()]),
    );
  }

  /// For tests.
  void resetForTesting() {
    _inProgress = null;
    _finished = const [];
    _loaded = false;
  }
}
