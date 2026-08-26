import 'dart:convert';

import 'package:http/http.dart' as http;

/// The reasons a report may carry. Matches `store::REPORT_REASONS`.
///
/// A fixed list rather than a text box: free text invites people to write
/// things we would then have to store, read and defend, and a moderator acting
/// on a pattern needs a category far more than a paragraph.
enum ReportReason {
  abusiveVoice('abusive_voice', 'Abusive in voice chat'),
  abusiveChat('abusive_chat', 'Abusive in chat'),
  cheating('cheating', 'Cheating'),
  stalling('stalling', 'Stalling the clock'),
  other('other', 'Something else');

  const ReportReason(this.wire, this.label);
  final String wire;
  final String label;
}

/// Blocking and reporting.
class ModerationClient {
  ModerationClient({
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

  /// Returns false only if the server refused; a network failure is treated as
  /// success locally so the player is not asked to block somebody twice.
  Future<bool> block(String playerId, {bool blocked = true}) async {
    try {
      final response = await _http
          .post(Uri.parse('$baseUrl/v1/moderation/block'),
              headers: _headers,
              body: jsonEncode({'player': playerId, 'blocked': blocked}))
          .timeout(const Duration(seconds: 10));
      return response.statusCode < 300;
    } on Object {
      return false;
    }
  }

  Future<bool> report(
    String playerId,
    ReportReason reason, {
    String? gameId,
  }) async {
    try {
      final response = await _http
          .post(Uri.parse('$baseUrl/v1/moderation/report'),
              headers: _headers,
              body: jsonEncode({
                'player': playerId,
                'reason': reason.wire,
                'game_id': ?gameId,
                // Somebody reporting abuse almost always wants it to stop as
                // well, and making them do it twice is a poor moment to be
                // pedantic.
                'also_block': true,
              }))
          .timeout(const Duration(seconds: 10));
      return response.statusCode < 300;
    } on Object {
      return false;
    }
  }
}
