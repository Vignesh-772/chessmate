import 'dart:convert';

import 'package:http/http.dart' as http;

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
