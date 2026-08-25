import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

import 'match_protocol.dart';

/// How a connection ended, for the UI to explain.
class Disconnected {
  const Disconnected(this.code, this.message);
  final int? code;
  final String message;
}

/// Talks to the game server.
///
/// Holds no game rules of its own: the server is authoritative, and this only
/// carries intent one way and truth the other. Reconnects with backoff, because
/// a phone changing from wifi to cellular mid-game is normal and losing on time
/// for it is not acceptable.
class MatchClient extends ChangeNotifier {
  MatchClient({
    required this.baseUrl,
    required this.accessToken,
    this.buildNumber = 1,
    this.platform = 'android',
    WebSocketChannel Function(Uri)? connector,
  }) : _connect = connector ?? WebSocketChannel.connect;

  final String baseUrl;
  final String accessToken;
  final int buildNumber;
  final String platform;
  final WebSocketChannel Function(Uri) _connect;

  WebSocketChannel? _channel;
  StreamSubscription<dynamic>? _subscription;
  Timer? _reconnect;
  int _attempt = 0;
  bool _closedByUs = false;

  final _events = StreamController<ServerEvent>.broadcast();
  Stream<ServerEvent> get events => _events.stream;

  Disconnected? _lastDisconnect;
  Disconnected? get lastDisconnect => _lastDisconnect;

  bool _connected = false;
  bool get isConnected => _connected;

  /// Increments per move so a rejection can be matched to the optimistic move
  /// that caused it.
  int _sequence = 0;

  Uri get _uri => Uri.parse(
        '$baseUrl/v1/ws?token=$accessToken&platform=$platform&build=$buildNumber',
      );

  void open() {
    _closedByUs = false;
    _attach();
  }

  void _attach() {
    try {
      final channel = _connect(_uri);
      _channel = channel;
      _subscription = channel.stream.listen(
        _onData,
        onDone: _onDone,
        onError: (Object _) => _onDone(),
        cancelOnError: false,
      );
      _connected = true;
      _attempt = 0;
      notifyListeners();
    } on Object {
      _onDone();
    }
  }

  void _onData(dynamic raw) {
    if (raw is! String) return;
    try {
      final decoded = jsonDecode(raw);
      if (decoded is! Map<String, dynamic>) return;
      final event = ServerEvent.parse(decoded);
      // Unknown messages are ignored. The server may be newer than we are, and
      // disconnecting on an unfamiliar message turns every deploy into an outage.
      if (event != null && !_events.isClosed) _events.add(event);
    } on Object {
      // Malformed frame: drop it rather than the connection.
    }
  }

  void _onDone() {
    _connected = false;
    final code = _channel?.closeCode;
    _lastDisconnect = Disconnected(code, CloseCode.describe(code));
    notifyListeners();

    if (_closedByUs) return;

    // These are terminal: retrying cannot fix an old build or a dead session.
    if (code == CloseCode.protocolTooOld ||
        code == CloseCode.authExpired ||
        code == CloseCode.accountRestricted) {
      return;
    }

    _attempt = (_attempt + 1).clamp(1, 6);
    final delay = Duration(milliseconds: 400 * (1 << (_attempt - 1)));
    _reconnect?.cancel();
    _reconnect = Timer(delay, _attach);
  }

  void _send(Map<String, dynamic> message) {
    final channel = _channel;
    if (channel == null || !_connected) return;
    try {
      channel.sink.add(jsonEncode(message));
    } on Object {
      // The socket died between the check and the write.
    }
  }

  void joinQueue(String timeControl) => _send(ClientMessage.queueJoin(timeControl));
  void leaveQueue() => _send(ClientMessage.queueLeave());
  void resign(String gameId) => _send(ClientMessage.resign(gameId));
  void requestState() => _send(ClientMessage.stateRequest());

  /// Sends a move and returns the sequence number it was sent under, so the
  /// caller can roll the right optimistic move back if it is rejected.
  int sendMove(String gameId, String uci) {
    final seq = ++_sequence;
    _send(ClientMessage.move(gameId, uci, seq));
    return seq;
  }

  Future<void> close() async {
    _closedByUs = true;
    _reconnect?.cancel();
    await _subscription?.cancel();
    await _channel?.sink.close();
    _connected = false;
  }

  @override
  void dispose() {
    unawaited(close());
    unawaited(_events.close());
    super.dispose();
  }
}
