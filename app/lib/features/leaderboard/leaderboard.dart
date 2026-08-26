import 'dart:convert';

import 'package:http/http.dart' as http;

/// One place on the board.
class LeaderboardEntry {
  const LeaderboardEntry({
    required this.rank,
    required this.userId,
    required this.publicId,
    required this.displayName,
    required this.rating,
    required this.gamesPlayed,
    required this.isYou,
  });

  final int rank;
  final String userId;

  /// The short id, shown so a player can be found or challenged by it.
  final String publicId;
  final String displayName;
  final int rating;
  final int gamesPlayed;
  final bool isYou;

  factory LeaderboardEntry.fromJson(Map<String, dynamic> json) =>
      LeaderboardEntry(
        rank: (json['rank'] as num?)?.toInt() ?? 0,
        userId: json['user_id'] as String? ?? '',
        publicId: json['public_id'] as String? ?? '',
        displayName: json['display_name'] as String? ?? 'Player',
        rating: json['rating'] as int? ?? 1500,
        gamesPlayed: json['games_played'] as int? ?? 0,
        isYou: json['is_you'] as bool? ?? false,
      );
}

class Leaderboard {
  const Leaderboard({
    required this.speed,
    required this.entries,
    required this.yourRank,
  });

  final String speed;
  final List<LeaderboardEntry> entries;

  /// Null while the player's rating is still provisional. That is a real
  /// answer, not a missing one: an unsettled rating has no place on a board.
  final int? yourRank;

  factory Leaderboard.fromJson(Map<String, dynamic> json) => Leaderboard(
        speed: json['speed'] as String? ?? 'blitz',
        entries: [
          for (final e in (json['entries'] as List<dynamic>? ?? const []))
            LeaderboardEntry.fromJson(e as Map<String, dynamic>),
        ],
        yourRank: (json['your_rank'] as num?)?.toInt(),
      );
}

class LeaderboardClient {
  LeaderboardClient({
    required this.baseUrl,
    required this.accessToken,
    http.Client? httpClient,
  }) : _http = httpClient ?? http.Client();

  final String baseUrl;
  final String accessToken;
  final http.Client _http;

  Future<Leaderboard?> fetch(String speed) async {
    try {
      final response = await _http
          .get(
            Uri.parse('$baseUrl/v1/leaderboard?speed=$speed'),
            headers: {'authorization': 'Bearer $accessToken'},
          )
          .timeout(const Duration(seconds: 12));
      if (response.statusCode >= 300) return null;
      return Leaderboard.fromJson(
        jsonDecode(response.body) as Map<String, dynamic>,
      );
    } on Object {
      return null;
    }
  }
}
