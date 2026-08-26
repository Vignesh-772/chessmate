import 'dart:convert';

import 'package:http/http.dart' as http;

/// A private game waiting for one specific person.
class Room {
  const Room({
    required this.id,
    required this.code,
    required this.hostId,
    required this.hostName,
    required this.timeControl,
    required this.rated,
    required this.status,
    required this.started,
  });

  final String id;

  /// Five characters, safe to read aloud.
  final String code;
  final String hostId;
  final String hostName;
  final String timeControl;
  final bool rated;
  final String status;

  /// True once both players are in and the server has started the game.
  final bool started;

  factory Room.fromJson(Map<String, dynamic> json) => Room(
        id: json['id'] as String,
        code: json['code'] as String? ?? '',
        hostId: json['host_id'] as String? ?? '',
        hostName: json['host_name'] as String? ?? 'Player',
        timeControl: json['time_control'] as String? ?? '',
        rated: json['rated'] as bool? ?? false,
        status: json['status'] as String? ?? 'open',
        started: json['started'] as bool? ?? false,
      );
}

/// Why a room request did not work, in terms the screen can act on.
enum RoomFailure {
  /// The server could not be reached at all.
  unreachable,

  /// The code is wrong, already used, or the room has expired.
  noSuchRoom,

  /// The host is no longer online.
  hostAway,

  /// One of the two is already in a game.
  alreadyPlaying,

  /// Anything else the server refused.
  rejected,
}

/// The result of asking for or claiming a room.
sealed class RoomResult {
  const RoomResult();
}

class RoomReady extends RoomResult {
  const RoomReady(this.room);
  final Room room;
}

class RoomRefused extends RoomResult {
  const RoomRefused(this.failure, this.message);
  final RoomFailure failure;

  /// The server's own wording where it has some, because it knows more about
  /// why than the client does.
  final String message;
}

class RoomsClient {
  RoomsClient({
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

  Future<RoomResult> create({
    required String timeControl,
    bool rated = false,
  }) =>
      _send(
        '/v1/rooms',
        {'time_control': timeControl, 'rated': rated},
      );

  Future<RoomResult> join(String code) =>
      _send('/v1/rooms/join', {'code': code.trim()});

  Future<void> cancel(String id) async {
    try {
      await _http
          .delete(Uri.parse('$baseUrl/v1/rooms/$id'), headers: _headers)
          .timeout(const Duration(seconds: 10));
    } on Object {
      // A room nobody cancelled expires on its own within half an hour, so
      // failing to tidy up is not worth telling anyone about.
    }
  }

  Future<RoomResult> _send(String path, Map<String, dynamic> body) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl$path'),
            headers: _headers,
            body: jsonEncode(body),
          )
          .timeout(const Duration(seconds: 12));

      if (response.statusCode < 300) {
        return RoomReady(
          Room.fromJson(jsonDecode(response.body) as Map<String, dynamic>),
        );
      }

      final json = _decode(response.body);
      final code = json['error'] as String? ?? '';
      final message = json['message'] as String? ?? 'That did not work.';
      return RoomRefused(
        switch (code) {
          'no_such_room' => RoomFailure.noSuchRoom,
          'host_away' => RoomFailure.hostAway,
          'already_playing' => RoomFailure.alreadyPlaying,
          _ => RoomFailure.rejected,
        },
        message,
      );
    } on Object {
      return const RoomRefused(
        RoomFailure.unreachable,
        'Could not reach the server. Check your connection and try again.',
      );
    }
  }

  Map<String, dynamic> _decode(String body) {
    try {
      return jsonDecode(body) as Map<String, dynamic>;
    } on Object {
      return const {};
    }
  }
}
