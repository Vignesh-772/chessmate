import 'dart:convert';

import 'package:http/http.dart' as http;

import '../../core/storage/game_store.dart';

/// One game somebody played, wherever it was played.
class HistoryEntry {
  const HistoryEntry({
    required this.id,
    required this.kind,
    required this.opponent,
    required this.outcome,
    required this.termination,
    required this.timeControl,
    required this.level,
    required this.ratingDelta,
    required this.playedWhite,
    required this.plyCount,
    required this.moves,
    required this.playedAt,
  });

  final String id;

  /// "online" | "computer" | "hot_seat".
  final String kind;
  final String opponent;

  /// From this player's point of view: "win" | "loss" | "draw".
  final String outcome;
  final String termination;
  final String? timeControl;
  final int? level;

  /// Only online games move a rating.
  final int? ratingDelta;
  final bool playedWhite;
  final int plyCount;

  /// UCI, so a game opens for review without a second request.
  final List<String> moves;
  final DateTime playedAt;

  bool get isOnline => kind == 'online';
  int get moveCount => (plyCount + 1) ~/ 2;

  /// The badge on the row. Online and offline are genuinely different things —
  /// one is rated and adjudicated, the other is neither — so the list says so
  /// rather than leaving somebody to infer it from the opponent's name.
  String get tag => switch (kind) {
        'online' => 'Online',
        'hot_seat' => 'Two players',
        _ => 'Computer',
      };

  String get subtitle {
    final parts = <String>[
      ?timeControl,
      terminationLabel,
      '$moveCount ${moveCount == 1 ? 'move' : 'moves'}',
    ];
    return parts.join('  ·  ');
  }

  String get terminationLabel => switch (termination) {
        'checkmate' => 'Checkmate',
        'resignation' => 'Resignation',
        'timeout' => 'Time',
        'stalemate' => 'Stalemate',
        'insufficient_material' => 'Insufficient material',
        'agreement' => 'Agreement',
        'abandoned' => 'Abandoned',
        'seventy_five_move_rule' => '75-move rule',
        'fivefold_repetition' => 'Repetition',
        '' => 'Finished',
        _ => termination,
      };

  /// The same game as this device recorded it.
  ///
  /// A game played against the computer or across one phone is written to
  /// local storage the moment it ends, and only reaches the server later —
  /// once there is an account to attach it to, if there ever is one. Reading
  /// the local copy is what lets somebody who has never signed in see the
  /// games they have actually played.
  ///
  /// Deliberately the same mapping the server's history query performs, down
  /// to the opponent's name, so a game does not change how it reads on the day
  /// it syncs.
  factory HistoryEntry.fromLocal(LocalGame game) => HistoryEntry(
        id: game.id,
        // `LocalGame.opponent` holds "computer" or "hot_seat", which is the
        // kind rather than a name; the server reads the same column the same
        // way.
        kind: game.opponent,
        opponent: game.opponent == 'hot_seat'
            ? 'Two players'
            : (game.level == null ? 'Computer' : 'Level ${game.level}'),
        outcome: game.outcome,
        termination: game.termination,
        timeControl: null,
        level: game.level,
        ratingDelta: null,
        playedWhite: game.playedWhite,
        plyCount: game.plyCount,
        moves: game.moves,
        playedAt: game.playedAt,
      );

  factory HistoryEntry.fromJson(Map<String, dynamic> json) => HistoryEntry(
        id: json['id'] as String,
        kind: json['kind'] as String? ?? 'online',
        opponent: json['opponent'] as String? ?? 'Opponent',
        outcome: json['outcome'] as String? ?? 'draw',
        termination: json['termination'] as String? ?? '',
        timeControl: json['time_control'] as String?,
        level: json['level'] as int?,
        ratingDelta: json['rating_delta'] as int?,
        playedWhite: json['played_white'] as bool? ?? true,
        plyCount: json['ply_count'] as int? ?? 0,
        moves: (json['moves'] as String? ?? '')
            .split(' ')
            .where((m) => m.isNotEmpty)
            .toList(),
        playedAt:
            DateTime.tryParse(json['played_at'] as String? ?? '')?.toLocal() ??
                DateTime.now(),
      );
}

class HistoryClient {
  HistoryClient({
    required this.baseUrl,
    required this.accessToken,
    http.Client? httpClient,
  }) : _http = httpClient ?? http.Client();

  final String baseUrl;
  final String accessToken;
  final http.Client _http;

  /// Null distinguishes "could not ask" from "nothing played yet", which the
  /// screen needs to say different things about.
  Future<List<HistoryEntry>?> fetch() async {
    try {
      final response = await _http
          .get(
            Uri.parse('$baseUrl/v1/history'),
            headers: {'authorization': 'Bearer $accessToken'},
          )
          .timeout(const Duration(seconds: 15));
      if (response.statusCode >= 300) return null;
      return [
        for (final row in jsonDecode(response.body) as List<dynamic>)
          HistoryEntry.fromJson(row as Map<String, dynamic>),
      ];
    } on Object {
      return null;
    }
  }
}

/// Every game this player can see, newest first.
///
/// Local storage is the source of truth for offline play (see `GameSync`), so
/// the device's own games are always in the list — with no account, with the
/// server down, and before a sync has ever run. The server's copy is folded in
/// on top of them where there is one.
///
/// Returns null only when there was a server to ask and asking failed *and*
/// this device has nothing of its own: that is the one case the screen has to
/// describe as an error rather than as an empty shelf.
Future<List<HistoryEntry>?> allGames({
  HistoryClient? client,
  GameStore? store,
}) async {
  final games = store ?? GameStore.instance;
  await games.load();
  final local = [for (final g in games.finished) HistoryEntry.fromLocal(g)];

  final remote = client == null ? const <HistoryEntry>[] : await client.fetch();
  if (remote == null) return local.isEmpty ? null : local;

  // Keyed by id, server last: a synced offline game comes back from both, and
  // the server's row is the same game with anything it knows extra on it.
  final merged = <String, HistoryEntry>{
    for (final g in local) g.id: g,
    for (final g in remote) g.id: g,
  };
  return merged.values.toList()
    ..sort((a, b) => b.playedAt.compareTo(a.playedAt));
}
