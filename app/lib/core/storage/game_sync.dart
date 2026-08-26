import 'dart:convert';

import 'package:http/http.dart' as http;

import 'game_store.dart';

/// Uploads offline games so a new phone still has the player's history.
///
/// One direction only, and deliberately: local storage is the source of truth
/// for offline play. Pulling the server's copy back down would let a failed
/// upload look like a deleted game, which is the worst way to lose one.
class GameSync {
  GameSync({
    required this.baseUrl,
    required this.accessToken,
    http.Client? httpClient,
    GameStore? store,
  })  : _http = httpClient ?? http.Client(),
        _store = store ?? GameStore.instance;

  final String baseUrl;
  final String accessToken;
  final http.Client _http;
  final GameStore _store;

  /// Sends everything not yet uploaded. Returns how many the server stored.
  ///
  /// Failure is silent by design. This runs in the background behind a screen
  /// somebody is using, and a game that did not upload today uploads tomorrow.
  Future<int> push() async {
    await _store.load();
    final pending = _store.unsynced;
    if (pending.isEmpty) return 0;

    // Bounded to match the server's limit on a batch.
    final batch = pending.take(200).toList();
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/local-games'),
            headers: {
              'content-type': 'application/json',
              'authorization': 'Bearer $accessToken',
            },
            body: jsonEncode({
              'games': [for (final g in batch) g.toWire()],
            }),
          )
          .timeout(const Duration(seconds: 15));
      if (response.statusCode >= 300) return 0;

      // Marked locally whatever the server counted: a game it already had is
      // still a game that no longer needs sending.
      await _store.markSynced([for (final g in batch) g.id]);
      final json = jsonDecode(response.body) as Map<String, dynamic>;
      return (json['stored'] as num?)?.toInt() ?? batch.length;
    } on Object {
      return 0;
    }
  }
}
