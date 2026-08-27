import 'dart:convert';

import 'package:http/http.dart' as http;

/// One speed pool's rating.
class RatingEntry {
  const RatingEntry({
    required this.speed,
    required this.rating,
    required this.provisional,
    required this.gamesPlayed,
  });

  final String speed;
  final int rating;

  /// A rating with too few games behind it. Shown with a `?` so the number
  /// does not imply a precision it has not earned.
  final bool provisional;
  final int gamesPlayed;

  factory RatingEntry.fromJson(Map<String, dynamic> json) => RatingEntry(
        speed: json['speed'] as String? ?? 'blitz',
        rating: json['rating'] as int? ?? 1500,
        provisional: json['provisional'] as bool? ?? true,
        gamesPlayed: json['games_played'] as int? ?? 0,
      );

  String get label => provisional ? '$rating?' : '$rating';
}

/// One finished game, already flipped into this player's point of view by the
/// server.
class GameSummary {
  const GameSummary({
    required this.id,
    required this.opponentId,
    required this.opponentName,
    required this.playedWhite,
    required this.timeControl,
    required this.outcome,
    required this.termination,
    required this.ratingDelta,
    required this.plyCount,
    required this.finishedAt,
  });

  final String id;
  final String opponentId;
  final String opponentName;
  final bool playedWhite;

  /// "win" | "loss" | "draw".
  final String outcome;
  final String timeControl;
  final String termination;
  final int? ratingDelta;
  final int plyCount;
  final DateTime finishedAt;

  factory GameSummary.fromJson(Map<String, dynamic> json) => GameSummary(
        id: json['id'] as String,
        opponentId: json['opponent_id'] as String? ?? '',
        opponentName: json['opponent_name'] as String? ?? 'Opponent',
        playedWhite: json['played_white'] as bool? ?? true,
        timeControl: json['time_control'] as String? ?? '',
        outcome: json['outcome'] as String? ?? 'draw',
        termination: json['termination'] as String? ?? '',
        ratingDelta: json['rating_delta'] as int?,
        plyCount: json['ply_count'] as int? ?? 0,
        finishedAt:
            DateTime.tryParse(json['finished_at'] as String? ?? '')?.toLocal() ??
                DateTime.now(),
      );

  /// The move count a player recognises, not the ply count.
  int get moveCount => (plyCount + 1) ~/ 2;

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
        _ => termination,
      };
}

class Profile {
  const Profile({
    required this.id,
    required this.publicId,
    required this.displayName,
    required this.linkedProviders,
    required this.ratings,
    required this.wins,
    required this.draws,
    required this.losses,
    required this.offlineWins,
    required this.offlineDraws,
    required this.offlineLosses,
    required this.points,
    required this.coins,
    required this.recentGames,
  });

  final String id;

  /// The short id a player reads out or is looked up by. Six characters from
  /// an alphabet with no 0/O or 1/I/L, because it gets typed by hand.
  final String publicId;
  final String displayName;

  /// Everything this account can be reached by, other than the device it was
  /// made on. Empty means it lives on this phone and nowhere else.
  ///
  /// Deliberately not "is guest". The account has been real since first
  /// launch — it has a name, an id, a rating and a game history. What it may
  /// not have is a way back to it from a second phone, and that is a different
  /// and much more useful thing to tell somebody.
  final List<String> linkedProviders;

  bool get isRecoverable => linkedProviders.isNotEmpty;
  bool get hasEmail => linkedProviders.contains('email');
  final List<RatingEntry> ratings;
  /// Rated games only — the ones the server adjudicated.
  final int wins;
  final int draws;
  final int losses;

  /// Games played away from the server. Counted apart because they are
  /// client-reported and unrated, and folding them into the rated record would
  /// make that record mean nothing.
  final int offlineWins;
  final int offlineDraws;
  final int offlineLosses;

  int get offlineGamesPlayed => offlineWins + offlineDraws + offlineLosses;
  int get allGamesPlayed => gamesPlayed + offlineGamesPlayed;

  /// Not awarded yet. Read from the server so switching them on is a server
  /// change rather than a release.
  final int points;
  final int coins;
  final List<GameSummary> recentGames;

  int get gamesPlayed => wins + draws + losses;

  factory Profile.fromJson(Map<String, dynamic> json) {
    final user = json['user'] as Map<String, dynamic>? ?? const {};
    return Profile(
      id: user['id'] as String? ?? '',
      publicId: user['public_id'] as String? ?? '',
      displayName: user['display_name'] as String? ?? 'Player',
      linkedProviders: [
        for (final p in (user['linked_providers'] as List<dynamic>? ?? const []))
          p as String,
      ],
      ratings: [
        for (final r in (json['ratings'] as List<dynamic>? ?? const []))
          RatingEntry.fromJson(r as Map<String, dynamic>),
      ],
      wins: json['wins'] as int? ?? 0,
      draws: json['draws'] as int? ?? 0,
      losses: json['losses'] as int? ?? 0,
      offlineWins: json['offline_wins'] as int? ?? 0,
      offlineDraws: json['offline_draws'] as int? ?? 0,
      offlineLosses: json['offline_losses'] as int? ?? 0,
      points: json['points'] as int? ?? 0,
      coins: json['coins'] as int? ?? 0,
      recentGames: [
        for (final g in (json['recent_games'] as List<dynamic>? ?? const []))
          GameSummary.fromJson(g as Map<String, dynamic>),
      ],
    );
  }

  /// The rating to show when there is only room for one: the pool they have
  /// played most. A player who has never played gets a provisional blitz 1500,
  /// which is honest rather than blank.
  RatingEntry get headline => ratings.isEmpty
      ? const RatingEntry(
          speed: 'blitz',
          rating: 1500,
          provisional: true,
          gamesPlayed: 0,
        )
      : ratings.first;
}

/// Reads profiles and finished games.
class ProfileClient {
  ProfileClient({
    required this.baseUrl,
    required this.accessToken,
    http.Client? httpClient,
  }) : _http = httpClient ?? http.Client();

  final String baseUrl;
  final String accessToken;
  final http.Client _http;

  Map<String, String> get _headers => {
        'authorization': 'Bearer $accessToken',
      };

  /// Returns null when the server cannot be reached or refuses.
  ///
  /// A profile is never worth an error screen: the rest of the app works
  /// without it, so the caller shows what it has and moves on.
  Future<Profile?> me() => _fetch('$baseUrl/v1/profile/me');

  Future<Profile?> of(String playerId) =>
      _fetch('$baseUrl/v1/profile/$playerId');

  Future<Profile?> _fetch(String url) async {
    try {
      final response = await _http
          .get(Uri.parse(url), headers: _headers)
          .timeout(const Duration(seconds: 10));
      if (response.statusCode >= 300) return null;
      return Profile.fromJson(
        jsonDecode(response.body) as Map<String, dynamic>,
      );
    } on Object {
      return null;
    }
  }

  /// Changes the name shown on the leaderboard and in game histories.
  ///
  /// Returns the server's complaint, or null on success — the rules about
  /// length live there, so repeating them here would be two places to change.
  Future<String?> rename(String name) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/me/name'),
            headers: {..._headers, 'content-type': 'application/json'},
            body: jsonEncode({'display_name': name}),
          )
          .timeout(const Duration(seconds: 10));
      if (response.statusCode < 300) return null;
      final json = jsonDecode(response.body) as Map<String, dynamic>;
      return json['message'] as String? ?? 'That name was not accepted.';
    } on Object {
      return 'Could not reach the server.';
    }
  }

  /// Attaches an email and password to this account.
  ///
  /// Not a sign-up: the account already exists and is holding the player's
  /// rating. This is how they get back to it from another phone.
  Future<String?> linkEmail(String email, String password) =>
      _authPost('/v1/auth/email/link', {
        'email': email,
        'password': password,
      });

  /// Attaches a Google or Apple identity to this account.
  ///
  /// Returns the server's message, or null on success. Until this deployment
  /// has OAuth credentials the server says so plainly, which is the honest
  /// thing to show rather than a button that appears to do nothing.
  Future<String?> link(String provider, String token) =>
      _authPost('/v1/auth/link', {'provider': provider, 'token': token});

  /// Returns the server's complaint, or null on success.
  Future<String?> _authPost(String path, Map<String, dynamic> body) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl$path'),
            headers: {..._headers, 'content-type': 'application/json'},
            body: jsonEncode(body),
          )
          .timeout(const Duration(seconds: 15));
      if (response.statusCode < 300) return null;
      final json = jsonDecode(response.body) as Map<String, dynamic>;
      return json['message'] as String? ?? 'That did not work.';
    } on Object {
      return 'Could not reach the server.';
    }
  }

  /// The moves of a finished game, in UCI, for review.
  Future<List<String>?> gameMoves(String gameId) async {
    try {
      final response = await _http
          .get(Uri.parse('$baseUrl/v1/games/$gameId'), headers: _headers)
          .timeout(const Duration(seconds: 10));
      if (response.statusCode >= 300) return null;
      final json = jsonDecode(response.body) as Map<String, dynamic>;
      return [
        for (final m in (json['moves'] as List<dynamic>? ?? const []))
          m as String,
      ];
    } on Object {
      return null;
    }
  }
}
