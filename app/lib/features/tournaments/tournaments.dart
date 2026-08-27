import 'dart:convert';

import 'package:http/http.dart' as http;

/// An arena: join whenever you like, get paired with whoever is free.
class Tournament {
  const Tournament({
    required this.id,
    required this.name,
    required this.timeControl,
    required this.status,
    required this.startsAt,
    required this.durationMinutes,
    required this.rated,
    required this.players,
    required this.joined,
    required this.code,
    required this.yourReady,
    this.yourScore,
    this.yourRank,
    this.yourGames,
  });

  final String id;

  /// The short code somebody shares to get others in.
  final String code;
  final String name;
  final String timeControl;

  /// "scheduled" | "running" | "finished" | "cancelled".
  final String status;
  final DateTime startsAt;
  final int durationMinutes;
  final bool rated;
  final int players;

  /// Whether this player is in it, and where they stand. Carried on the row so
  /// the list needs no request per arena to answer "am I in this one".
  final bool joined;
  final int? yourScore;
  final int? yourRank;
  final int? yourGames;

  /// Whether this player has said they want another game right now. Joining is
  /// not being ready: an arena you are in but not ready for is a lobby.
  final bool yourReady;

  factory Tournament.fromJson(Map<String, dynamic> json) => Tournament(
    id: json['id'] as String,
    name: json['name'] as String? ?? 'Arena',
    timeControl: json['time_control'] as String? ?? '',
    status: json['status'] as String? ?? 'scheduled',
    startsAt:
        DateTime.tryParse(json['starts_at'] as String? ?? '')?.toLocal() ??
        DateTime.now(),
    durationMinutes: json['duration_minutes'] as int? ?? 60,
    rated: json['rated'] as bool? ?? true,
    players: (json['players'] as num?)?.toInt() ?? 0,
    code: json['code'] as String? ?? '',
    joined: json['joined'] as bool? ?? false,
    yourReady: json['your_ready'] as bool? ?? false,
    yourScore: (json['your_score'] as num?)?.toInt(),
    yourRank: (json['your_rank'] as num?)?.toInt(),
    yourGames: (json['your_games'] as num?)?.toInt(),
  );

  bool get isRunning => status == 'running';

  /// What this player has done in it, if anything. Null when they have not
  /// joined, which is a different thing from having joined and scored nothing.
  String? get yourStanding {
    if (!joined) return null;
    final games = yourGames ?? 0;
    if (games == 0) return 'You are in — no games yet';
    return '${yourScore ?? 0} '
        '${(yourScore ?? 0) == 1 ? 'point' : 'points'}'
        '${yourRank == null ? '' : ', ${_ordinal(yourRank!)}'}'
        ' from $games ${games == 1 ? 'game' : 'games'}';
  }

  static String _ordinal(int n) {
    if (n % 100 >= 11 && n % 100 <= 13) return '${n}th';
    return switch (n % 10) {
      1 => '${n}st',
      2 => '${n}nd',
      3 => '${n}rd',
      _ => '${n}th',
    };
  }

  bool get isFinished => status == 'finished';

  DateTime get endsAt => startsAt.add(Duration(minutes: durationMinutes));

  /// When it starts, or how long is left, in the fewest words that are true.
  String timing(DateTime now) {
    if (isFinished) return 'Finished';
    if (isRunning) {
      final left = endsAt.difference(now);
      if (left.isNegative) return 'Finishing';
      return '${_short(left)} left';
    }
    final until = startsAt.difference(now);
    if (until.isNegative) return 'Starting';
    return 'in ${_short(until)}';
  }

  static String _short(Duration d) {
    if (d.inHours >= 1) return '${d.inHours}h ${d.inMinutes % 60}m';
    if (d.inMinutes >= 1) return '${d.inMinutes}m';
    return '${d.inSeconds}s';
  }
}

/// One line of the leaderboard.
class Standing {
  const Standing({
    required this.userId,
    required this.displayName,
    required this.score,
    required this.gamesPlayed,
    required this.wins,
    required this.draws,
    required this.losses,
    required this.onStreak,
  });

  final String userId;
  final String displayName;
  final int score;
  final int gamesPlayed;
  final int wins;
  final int draws;
  final int losses;

  /// Their next win is worth double.
  final bool onStreak;

  factory Standing.fromJson(Map<String, dynamic> json) => Standing(
    userId: json['user_id'] as String? ?? '',
    displayName: json['display_name'] as String? ?? 'Player',
    score: json['score'] as int? ?? 0,
    gamesPlayed: json['games_played'] as int? ?? 0,
    wins: json['wins'] as int? ?? 0,
    draws: json['draws'] as int? ?? 0,
    losses: json['losses'] as int? ?? 0,
    onStreak: json['on_streak'] as bool? ?? false,
  );
}

class TournamentDetail {
  const TournamentDetail({
    required this.tournament,
    required this.standings,
    required this.joined,
  });

  final Tournament tournament;
  final List<Standing> standings;
  final bool joined;

  factory TournamentDetail.fromJson(Map<String, dynamic> json) =>
      TournamentDetail(
        tournament: Tournament.fromJson(json),
        standings: [
          for (final s in (json['standings'] as List<dynamic>? ?? const []))
            Standing.fromJson(s as Map<String, dynamic>),
        ],
        joined: json['joined'] as bool? ?? false,
      );
}

class TournamentsClient {
  TournamentsClient({
    required this.baseUrl,
    required this.accessToken,
    http.Client? httpClient,
  }) : _http = httpClient ?? http.Client();

  final String baseUrl;
  final String accessToken;
  final http.Client _http;

  Map<String, String> get _headers => {
    'content-type': 'application/json',
    'authorization': 'Bearer $accessToken',
  };

  /// Null distinguishes "could not ask" from "nothing is on", which the screen
  /// needs to say different things about.
  Future<List<Tournament>?> list() async {
    try {
      final response = await _http
          .get(Uri.parse('$baseUrl/v1/tournaments'), headers: _headers)
          .timeout(const Duration(seconds: 12));
      if (response.statusCode >= 300) return null;
      return [
        for (final t in jsonDecode(response.body) as List<dynamic>)
          Tournament.fromJson(t as Map<String, dynamic>),
      ];
    } on Object {
      return null;
    }
  }

  Future<TournamentDetail?> detail(String id) async {
    try {
      final response = await _http
          .get(Uri.parse('$baseUrl/v1/tournaments/$id'), headers: _headers)
          .timeout(const Duration(seconds: 12));
      if (response.statusCode >= 300) return null;
      return TournamentDetail.fromJson(
        jsonDecode(response.body) as Map<String, dynamic>,
      );
    } on Object {
      return null;
    }
  }

  Future<Tournament?> create({
    required String name,
    required String timeControl,
    int startsInMinutes = 0,
    int durationMinutes = 60,
  }) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/tournaments'),
            headers: _headers,
            body: jsonEncode({
              'name': name,
              'time_control': timeControl,
              'starts_in_minutes': startsInMinutes,
              'duration_minutes': durationMinutes,
            }),
          )
          .timeout(const Duration(seconds: 12));
      if (response.statusCode >= 300) return null;
      return Tournament.fromJson(
        jsonDecode(response.body) as Map<String, dynamic>,
      );
    } on Object {
      return null;
    }
  }

  Future<bool> join(String id) => _act('/v1/tournaments/$id/join');

  /// Joins by the code somebody shared. Null on failure.
  Future<Tournament?> joinByCode(String code) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/tournaments/join-by-code'),
            headers: _headers,
            body: jsonEncode({'code': code.trim()}),
          )
          .timeout(const Duration(seconds: 12));
      if (response.statusCode >= 300) return null;
      return Tournament.fromJson(
        jsonDecode(response.body) as Map<String, dynamic>,
      );
    } on Object {
      return null;
    }
  }

  /// Says whether this player wants to be paired right now.
  Future<Tournament?> setReady(String id, {required bool ready}) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/tournaments/$id/ready'),
            headers: _headers,
            body: jsonEncode({'ready': ready}),
          )
          .timeout(const Duration(seconds: 12));
      if (response.statusCode >= 300) return null;
      return Tournament.fromJson(
        jsonDecode(response.body) as Map<String, dynamic>,
      );
    } on Object {
      return null;
    }
  }

  Future<bool> leave(String id) => _act('/v1/tournaments/$id/leave');

  Future<bool> _act(String path) async {
    try {
      final response = await _http
          .post(Uri.parse('$baseUrl$path'), headers: _headers)
          .timeout(const Duration(seconds: 12));
      return response.statusCode < 300;
    } on Object {
      return false;
    }
  }
}
