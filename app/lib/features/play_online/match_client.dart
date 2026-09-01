import 'dart:async';
import 'dart:convert';
import 'dart:io' show Platform;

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
    // Both of these are what the server's version gate reads. A wrong default
    // that nobody passes is not a cosmetic bug: `build` decides whether this
    // client is too old, and `platform` decides *which* floor it is compared
    // against. Defaulting them to a literal `1` and `'android'` meant every
    // install claimed to be build 1, and every iPhone was gated against the
    // Android floor. Both defaults now come from the same places the rest of
    // the app reads them, so a caller who forgets still sends the truth.
    int? buildNumber,
    String? platform,
    WebSocketChannel Function(Uri)? connector,
  })  : buildNumber = buildNumber ??
            const int.fromEnvironment('CHESSMATE_BUILD', defaultValue: 1),
        platform = platform ?? (Platform.isAndroid ? 'android' : 'ios'),
        _connect = connector ?? WebSocketChannel.connect;

  /// Where the server is. Accepts either the API base (`https://…`) or a
  /// socket base (`wss://…`) — [_uri] normalises it either way.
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

  /// Whether a retry is scheduled or in flight.
  ///
  /// Distinct from simply not being connected, and the distinction is the
  /// whole of what a player needs to know: a drop the client is working on is
  /// something to wait out, and a drop it has given up on — an expired session,
  /// a build the server will not talk to — is something to act on. Both looked
  /// identical, which is why a wobble on the train read as the game freezing.
  bool get isReconnecting => !_connected && !_closedByUs && _reconnect != null;

  /// Increments per move so a rejection can be matched to the optimistic move
  /// that caused it.
  int _sequence = 0;

  /// The socket URL, built rather than concatenated.
  ///
  /// **The port must be explicit.** Dart's `Uri` knows a default port for
  /// `http` and `https` and for nothing else, so `Uri.port` on a `wss://` URL
  /// with no port returns `0` — not 443. `dart:io` rewrites the URL back to
  /// `https` for the handshake and carries that zero through, so
  /// `wss://api.example.com/v1/ws` is dialled as
  /// `https://api.example.com:0/v1/ws` and never upgrades.
  ///
  /// It is invisible in development, which is why it shipped: a dev server is
  /// `ws://localhost:8080`, and an explicit port survives the rewrite intact.
  /// Only a real host, which carries no port, is broken.
  Uri get _uri {
    final base = Uri.parse(baseUrl);
    final secure = base.isScheme('https') || base.isScheme('wss');
    return base.replace(
      scheme: secure ? 'wss' : 'ws',
      port: base.hasPort ? base.port : (secure ? 443 : 80),
      path: '/v1/ws',
      queryParameters: {
        'token': accessToken,
        'platform': platform,
        'build': '$buildNumber',
      },
    );
  }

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

      // `WebSocketChannel.connect` is lazy: a handshake that never completes
      // fails on `ready`, and the stream's `onError` above never sees it.
      // Unawaited, that rejection escapes to the zone, where Crashlytics
      // records it as a *fatal* error — so a routine failed connection killed
      // the app and the backoff below never ran. Routing it to `_onDone` is
      // what makes this class's reconnection actually reachable.
      unawaited(channel.ready.catchError((Object _) => _onDone()));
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
    // Again, now that a retry is actually scheduled: the notification above
    // went out while `isReconnecting` was still false, so a listener reading it
    // there would have been told this was a dead connection.
    notifyListeners();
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
