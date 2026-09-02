import 'dart:async';
import 'dart:convert';

import 'package:chessmate/features/play_online/match_client.dart';
import 'package:chessmate/features/play_online/match_protocol.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:stream_channel/stream_channel.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

/// A channel the test drives directly, standing in for the server.
class FakeChannel with StreamChannelMixin<dynamic> implements WebSocketChannel {
  FakeChannel();

  final _incoming = StreamController<dynamic>.broadcast();
  final sent = <Map<String, dynamic>>[];
  int? _closeCode;

  void serverSends(Map<String, dynamic> message) =>
      _incoming.add(jsonEncode(message));

  void serverCloses({int? code}) {
    _closeCode = code;
    _incoming.close();
  }

  @override
  Stream<dynamic> get stream => _incoming.stream;

  @override
  WebSocketSink get sink => _FakeSink(this);

  @override
  int? get closeCode => _closeCode;

  @override
  String? get closeReason => null;

  @override
  String? get protocol => null;

  @override
  Future<void> get ready => Future.value();
}

class _FakeSink implements WebSocketSink {
  _FakeSink(this.channel);
  final FakeChannel channel;

  @override
  void add(dynamic data) =>
      channel.sent.add(jsonDecode(data as String) as Map<String, dynamic>);

  @override
  Future<void> close([int? closeCode, String? closeReason]) async {}

  @override
  void addError(Object error, [StackTrace? stackTrace]) {}

  @override
  Future<void> addStream(Stream<dynamic> stream) async {}

  @override
  Future<void> get done => Future.value();
}

MatchClient clientOn(FakeChannel channel) => MatchClient(
      baseUrl: 'wss://example.invalid',
      accessToken: 'token',
      connector: (_) => channel,
    );

void main() {
  group('protocol parsing', () {
    test('reads a match', () {
      final event = ServerEvent.parse({
        't': 'match_found',
        'game_id': 'g1',
        'your_colour': 'black',
        'opponent': 'p2',
        'time_control': '3+2',
        'white_ms': 180000,
        'black_ms': 180000,
      }) as MatchFound;
      expect(event.yourColour, Side.black);
      expect(event.timeControl, '3+2');
    });

    test('a match names both players and their ratings', () {
      // The screen puts these either side of the board, so a rename on the
      // server would leave two anonymous clocks rather than an error.
      final event = ServerEvent.parse({
        't': 'match_found',
        'game_id': 'g1',
        'your_colour': 'white',
        'opponent': 'p2',
        'time_control': '3+2',
        'white_ms': 180000,
        'black_ms': 180000,
        'you': {'name': 'Vidit', 'rating': 1842, 'provisional': false},
        'opponent_profile': {
          'name': 'Nihal',
          'rating': 1907,
          'provisional': true,
        },
      }) as MatchFound;
      expect(event.you.name, 'Vidit');
      expect(event.you.ratingLabel, '1842');
      expect(event.opponentProfile.name, 'Nihal');
      expect(
        event.opponentProfile.ratingLabel,
        '1907?',
        reason: 'a provisional rating must carry its "?" or the number '
            'implies a precision it has not earned',
      );
    });

    test('a match without profiles is still playable', () {
      // An older server, or one whose lookup failed. Nobody should be unable
      // to play because a display name did not load.
      final event = ServerEvent.parse({
        't': 'match_found',
        'game_id': 'g1',
        'your_colour': 'white',
        'opponent': 'p2',
        'time_control': '3+2',
        'white_ms': 180000,
        'black_ms': 180000,
      }) as MatchFound;
      expect(event.opponentProfile.name, 'Player');
      expect(event.opponentProfile.provisional, isTrue);
    });

    test('resuming reintroduces the players', () {
      // A client resumed after being killed never saw match_found, so this is
      // the only place it can learn who it is playing.
      final event = ServerEvent.parse({
        't': 'state_resume',
        'game_id': 'g1',
        'fen': '8/8/8/8/8/8/8/8 w - - 0 1',
        'history': <String>[],
        'white_ms': 1000,
        'black_ms': 1000,
        'your_colour': 'black',
        'opponent': 'p2',
        'you': {'name': 'Vidit', 'rating': 1842, 'provisional': false},
        'opponent_profile': {
          'name': 'Nihal',
          'rating': 1907,
          'provisional': false,
        },
      }) as StateResume;
      expect(event.opponentProfile.name, 'Nihal');
      expect(event.you.ratingLabel, '1842');
      expect(event.opponent, 'p2', reason: 'blocking and reporting need the id');
    });

    test('an unknown message is ignored rather than fatal', () {
      // The server may be newer than we are. Disconnecting on an unfamiliar
      // message would turn every deploy into an outage.
      expect(ServerEvent.parse({'t': 'something_from_the_future'}), isNull);
    });

    test('game over reads as a sentence, from the right side', () {
      const over = GameOver(gameId: 'g', result: 'white_wins', reason: 'timeout');
      expect(over.describe(Side.white), 'You won on time');
      expect(over.describe(Side.black), 'You lost on time');

      const drawn = GameOver(gameId: 'g', result: 'draw', reason: 'stalemate');
      expect(drawn.describe(Side.white), 'Draw by stalemate');
    });

    test('close codes are explained, including ones we do not know', () {
      expect(CloseCode.describe(CloseCode.protocolTooOld),
          contains('no longer play online'));
      expect(CloseCode.describe(CloseCode.authExpired), contains('Sign in'));
      expect(CloseCode.describe(1006), 'Connection lost.');
      expect(CloseCode.describe(null), 'Connection lost.');
    });
  });

  group('the client', () {
    test('surfaces events from the server', () async {
      final channel = FakeChannel();
      final client = clientOn(channel)..open();
      final received = <ServerEvent>[];
      client.events.listen(received.add);

      channel.serverSends({
        't': 'move_applied',
        'game_id': 'g1',
        'uci': 'e2e4',
        'san': 'e4',
        'fen': 'x',
        'white_ms': 1000,
        'black_ms': 2000,
      });
      await Future<void>.delayed(Duration.zero);

      expect(received.length, 1);
      expect((received.first as MoveApplied).san, 'e4');
    });

    test('numbers each move so a rejection can be matched to it', () {
      final channel = FakeChannel();
      final client = clientOn(channel)..open();

      expect(client.sendMove('g1', 'e2e4'), 1);
      expect(client.sendMove('g1', 'd2d4'), 2);
      expect(channel.sent.map((m) => m['seq']), [1, 2]);
      expect(channel.sent.first['t'], 'move_make');
    });

    test('a malformed frame does not take the connection down', () async {
      final channel = FakeChannel();
      final client = clientOn(channel)..open();
      final received = <ServerEvent>[];
      client.events.listen(received.add);

      channel._incoming.add('this is not json');
      channel.serverSends({'t': 'pong'});
      await Future<void>.delayed(Duration.zero);

      expect(received.length, 1, reason: 'the good frame still arrived');
      expect(client.isConnected, isTrue);
    });

    test('an old-build close is terminal and not retried', () async {
      final channel = FakeChannel();
      final client = clientOn(channel)..open();
      channel.serverCloses(code: CloseCode.protocolTooOld);
      await Future<void>.delayed(const Duration(milliseconds: 10));

      expect(client.isConnected, isFalse);
      expect(client.lastDisconnect!.message, contains('no longer play online'));
      // Retrying cannot fix an old build; a reconnect loop would just spin.
      await Future<void>.delayed(const Duration(milliseconds: 600));
      expect(client.isConnected, isFalse);
    });

    test('a network drop is retried, and says so while it is', () async {
      // "Not connected" covered two situations a player has to tell apart: one
      // the client is working on, which you wait out, and one it has given up
      // on, which you have to act on. Both showed the same thing, so a wobble
      // on the train read as the game having frozen.
      final channel = FakeChannel();
      final client = clientOn(channel)..open();
      expect(client.isReconnecting, isFalse);

      channel.serverCloses();
      await Future<void>.delayed(const Duration(milliseconds: 10));

      expect(client.isConnected, isFalse);
      expect(client.isReconnecting, isTrue,
          reason: 'an ordinary drop is worth waiting out');
    });

    test('a terminal close is not described as reconnecting', () async {
      // Nothing is coming back, so telling somebody to wait is a lie that
      // costs them the game.
      final channel = FakeChannel();
      final client = clientOn(channel)..open();
      channel.serverCloses(code: CloseCode.authExpired);
      await Future<void>.delayed(const Duration(milliseconds: 10));

      expect(client.isConnected, isFalse);
      expect(client.isReconnecting, isFalse);
      expect(client.lastDisconnect!.message, contains('session expired'));
    });

    test('closing on purpose is not a reconnect either', () async {
      final channel = FakeChannel();
      final client = clientOn(channel)..open();
      await client.close();
      expect(client.isReconnecting, isFalse);
    });

    test('queueing and resigning reach the wire', () {
      final channel = FakeChannel();
      final client = clientOn(channel)..open();
      client.joinQueue('3+2');
      client.resign('g1');
      client.leaveQueue();
      expect(channel.sent.map((m) => m['t']),
          ['queue_join', 'resign', 'queue_leave']);
      expect(channel.sent.first['time_control'], '3+2');
    });

    test('sending before the socket is open is dropped, not thrown', () {
      final channel = FakeChannel();
      final client = clientOn(channel);
      // Never opened.
      expect(() => client.joinQueue('3+2'), returnsNormally);
      expect(channel.sent, isEmpty);
    });
  });
}
