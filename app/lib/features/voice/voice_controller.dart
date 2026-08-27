import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;

/// What voice is doing, from the interface's point of view.
enum VoiceState {
  /// Never asked for. The button says "Talk".
  idle,

  /// Asking the server for a token.
  connecting,

  /// In the room, microphone closed. Push to talk.
  connected,

  /// Microphone open.
  transmitting,

  /// The server has no LiveKit credentials.
  notConfigured,

  /// This account may not use voice. Under-13 accounts, permanently.
  notPermitted,

  /// Voice is switched off for everybody right now.
  killSwitched,

  /// Something went wrong and trying again might help.
  failed,
}

/// A join token for one game's voice room.
class VoiceGrant {
  const VoiceGrant({
    required this.url,
    required this.token,
    required this.room,
    required this.startsEnabled,
  });

  final String url;
  final String token;
  final String room;

  /// Under-18 accounts may talk but do not start switched on. Decided by the
  /// server so an old build cannot decide otherwise.
  final bool startsEnabled;
}

/// Drives voice chat for one game.
///
/// Deliberately split from the audio transport. Everything here — asking for a
/// token, what the server said, what the button should show — is testable with
/// no microphone, no network and no LiveKit account. Only [transport] touches
/// audio, and it is the single thing that needs a real LiveKit project.
class VoiceController extends ChangeNotifier {
  VoiceController({
    required this.baseUrl,
    required this.accessToken,
    required this.gameId,
    this.transport,
    http.Client? httpClient,
  }) : _http = httpClient ?? http.Client();

  final String baseUrl;
  final String accessToken;
  final String gameId;
  final http.Client _http;

  /// Null until a LiveKit project exists. The UI reports [VoiceState.notConfigured]
  /// rather than pretending, because a microphone button that does nothing is
  /// worse than one that is honestly absent.
  final VoiceTransport? transport;

  VoiceState _state = VoiceState.idle;
  VoiceState get state => _state;

  String? _detail;
  String? get detail => _detail;

  bool _opponentMuted = false;
  bool get opponentMuted => _opponentMuted;

  bool _opponentSpeaking = false;
  bool get opponentSpeaking => _opponentSpeaking;

  /// True when the button should be offered at all.
  bool get isAvailable =>
      _state != VoiceState.notPermitted &&
      _state != VoiceState.notConfigured &&
      _state != VoiceState.killSwitched;

  void _set(VoiceState state, [String? detail]) {
    _state = state;
    _detail = detail;
    notifyListeners();
  }

  /// Asks the server whether this player may talk in this game, and joins.
  Future<void> join() async {
    if (_state == VoiceState.connecting) return;
    _set(VoiceState.connecting);

    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/voice/token'),
            headers: {
              'content-type': 'application/json',
              'authorization': 'Bearer $accessToken',
            },
            body: jsonEncode({'game_id': gameId}),
          )
          .timeout(const Duration(seconds: 10));

      switch (response.statusCode) {
        case 200:
          final json = jsonDecode(response.body) as Map<String, dynamic>;
          final grant = VoiceGrant(
            url: json['url'] as String,
            token: json['token'] as String,
            room: json['room'] as String,
            startsEnabled: json['starts_enabled'] == true,
          );
          if (transport == null) {
            _set(VoiceState.notConfigured,
                'This build has no voice transport yet.');
            return;
          }
          await transport!.connect(grant);
          // Connected, microphone shut — for everybody, including the accounts
          // the server would allow to start open. `startsEnabled` is a
          // permission, not an instruction, and joining a call already
          // transmitting is how somebody's kitchen ends up in a stranger's
          // game. Opening it is one tap away and is the player's decision.
          _set(VoiceState.connected);

        case 403:
          _set(VoiceState.notPermitted,
              'Voice chat is not available for your age group.');
        case 503 when _codeOf(response.body) == 'voice_disabled':
          _set(VoiceState.killSwitched, 'Voice chat is switched off right now.');
        case 503:
          _set(VoiceState.notConfigured, 'Voice chat is not set up yet.');
        default:
          _set(VoiceState.failed, 'Could not join voice chat.');
      }
    } on Object {
      _set(VoiceState.failed, 'Could not reach voice chat.');
    }
  }

  /// Push-to-talk. Held down, not toggled: an open microphone somebody has
  /// forgotten about is how people get broadcast by accident.
  Future<void> setTransmitting(bool on) async {
    if (_state != VoiceState.connected && _state != VoiceState.transmitting) {
      return;
    }
    await transport?.setMicrophoneEnabled(on);
    _set(on ? VoiceState.transmitting : VoiceState.connected);
  }

  Future<void> setOpponentMuted(bool muted) async {
    _opponentMuted = muted;
    await transport?.setOpponentMuted(muted);
    notifyListeners();
  }

  @visibleForTesting
  void debugSetOpponentSpeaking(bool speaking) {
    _opponentSpeaking = speaking;
    notifyListeners();
  }

  Future<void> leave() async {
    await transport?.disconnect();
    _set(VoiceState.idle);
  }

  static String? _codeOf(String body) {
    try {
      return (jsonDecode(body) as Map<String, dynamic>)['error'] as String?;
    } on Object {
      return null;
    }
  }

  @override
  void dispose() {
    transport?.disconnect();
    super.dispose();
  }
}

/// The audio half.
///
/// One implementation is needed, over LiveKit, and it is the only part of voice
/// that cannot be written or tested without a LiveKit project: everything above
/// this line is exercised by `voice_test.dart` today.
abstract interface class VoiceTransport {
  Future<void> connect(VoiceGrant grant);
  Future<void> setMicrophoneEnabled(bool enabled);
  Future<void> setOpponentMuted(bool muted);
  Future<void> disconnect();
}
