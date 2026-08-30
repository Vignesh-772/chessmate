import 'dart:async';

import 'package:chessmate/features/play_online/match_client.dart';
import 'package:chessmate/features/play_online/match_protocol.dart';
import 'package:chessmate/features/play_online/online_game_page.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:stream_channel/stream_channel.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

/// A socket that is open and says nothing, so the page can be driven by the
/// events the test hands it rather than by a server.
class _SilentChannel with StreamChannelMixin<dynamic> implements WebSocketChannel {
  _SilentChannel();

  final _incoming = StreamController<dynamic>.broadcast();
  final _outgoing = StreamController<dynamic>();

  void deliver(String message) => _incoming.add(message);

  @override
  Stream<dynamic> get stream => _incoming.stream;

  @override
  WebSocketSink get sink => _FakeSink(_outgoing);

  @override
  int? get closeCode => null;

  @override
  String? get closeReason => null;

  @override
  String? get protocol => null;

  @override
  Future<void> get ready => Future.value();
}

class _FakeSink implements WebSocketSink {
  _FakeSink(this._controller);
  final StreamController<dynamic> _controller;

  @override
  void add(dynamic data) => _controller.add(data);

  @override
  Future<void> close([int? closeCode, String? closeReason]) async {}

  @override
  void addError(Object error, [StackTrace? stackTrace]) {}

  @override
  Future<void> addStream(Stream<dynamic> stream) async {}

  @override
  Future<void> get done => _controller.done;
}

const _match = MatchFound(
  gameId: 'g1',
  yourColour: Side.white,
  opponent: 'p2',
  you: PlayerProfile(name: 'Vidit', rating: 1842, provisional: false),
  opponentProfile:
      PlayerProfile(name: 'Nihal', rating: 1907, provisional: true),
  timeControl: '3+2',
  whiteMs: 180000,
  blackMs: 180000,
);

void main() {
  setUp(() => SharedPreferences.setMockInitialValues({}));

  Future<_SilentChannel> pumpGame(WidgetTester tester) async {
    final channel = _SilentChannel();
    await tester.pumpWidget(
      MaterialApp(
        home: OnlineGamePage(
          client: MatchClient(
            baseUrl: 'wss://example.invalid',
            accessToken: 'token',
            connector: (_) => channel,
          ),
          timeControl: '3+2',
          apiBaseUrl: 'https://example.invalid',
          accessToken: 'token',
          initialMatch: _match,
        ),
      ),
    );
    // Not pumpAndSettle: the page runs a 200ms clock ticker forever, so
    // settling never happens.
    await tester.pump(const Duration(milliseconds: 50));
    return channel;
  }

  testWidgets('the board names both players and shows their ratings',
      (tester) async {
    // Before this the header read "Opponent" and "You": the wire carried only
    // an opaque id, so there was nothing else it could say.
    await pumpGame(tester);

    expect(find.text('Nihal'), findsOneWidget);
    expect(find.text('Vidit'), findsOneWidget);
    expect(
      find.text('1907?'),
      findsOneWidget,
      reason: 'a provisional rating keeps its "?" on the board, the same way '
          'the profile screen shows it',
    );
    expect(find.text('1842'), findsOneWidget);
  });

  testWidgets('the old anonymous labels are gone', (tester) async {
    await pumpGame(tester);
    expect(find.text('Opponent'), findsNothing);
    expect(find.text('You'), findsNothing);
  });

  testWidgets('a resume after a restart reintroduces the players',
      (tester) async {
    // The page is rebuilt with no match in hand -- what happens when the app
    // was killed mid-game -- so state_resume is the only thing that can name
    // the opponent.
    final channel = _SilentChannel();
    await tester.pumpWidget(
      MaterialApp(
        home: OnlineGamePage(
          client: MatchClient(
            baseUrl: 'wss://example.invalid',
            accessToken: 'token',
            connector: (_) => channel,
          ),
          timeControl: '3+2',
          apiBaseUrl: 'https://example.invalid',
          accessToken: 'token',
        ),
      ),
    );
    await tester.pump(const Duration(milliseconds: 50));

    channel.deliver(
      '{"t":"state_resume","game_id":"g1","fen":'
      '"rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",'
      '"history":[],"white_ms":120000,"black_ms":120000,'
      '"your_colour":"white","opponent":"p2",'
      '"you":{"name":"Vidit","rating":1842,"provisional":false},'
      '"opponent_profile":{"name":"Nihal","rating":1907,"provisional":false}}',
    );
    await tester.pump(const Duration(milliseconds: 50));

    expect(find.text('Nihal'), findsOneWidget);
    expect(find.text('1907'), findsOneWidget);
  });
}
