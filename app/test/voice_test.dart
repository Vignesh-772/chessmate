import 'package:chessmate/features/voice/voice_bar.dart';
import 'package:chessmate/features/voice/voice_controller.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// Stands in for LiveKit. Everything except the audio itself is testable, and
/// this is where the untestable part stops.
class FakeTransport implements VoiceTransport {
  bool connected = false;
  bool micOn = false;
  bool opponentMuted = false;

  @override
  Future<void> connect(VoiceGrant grant) async => connected = true;
  @override
  Future<void> setMicrophoneEnabled(bool enabled) async => micOn = enabled;
  @override
  Future<void> setOpponentMuted(bool muted) async => opponentMuted = muted;
  @override
  Future<void> disconnect() async => connected = false;
}

const _grant = '''
{"url":"wss://x.livekit.cloud","token":"jwt","room":"chessmate-game-g1",
 "starts_enabled":true}
''';

VoiceController controllerFor(
  int status, {
  String body = _grant,
  VoiceTransport? transport,
  Object? throwing,
}) =>
    VoiceController(
      baseUrl: 'https://example.invalid',
      accessToken: 'token',
      gameId: 'g1',
      transport: transport,
      httpClient: MockClient((_) async {
        if (throwing != null) throw throwing;
        return http.Response(body, status);
      }),
    );

void main() {
  group('what the server says', () {
    test('a grant joins the room with the microphone shut', () async {
      // Even though this grant permits transmitting. `starts_enabled` says
      // whether the account MAY talk; it is not a request to start, and
      // joining a call already transmitting is how somebody's kitchen ends up
      // in a stranger's game.
      final transport = FakeTransport();
      final voice = controllerFor(200, transport: transport);
      await voice.join();

      expect(voice.state, VoiceState.connected);
      expect(voice.state, isNot(VoiceState.transmitting));
      expect(transport.connected, isTrue);
      expect(voice.isAvailable, isTrue);
    });

    test('an account that may not start open is also merely connected',
        () async {
      // Same outcome by a different route: the server refuses, and the client
      // was not going to anyway.
      final voice = controllerFor(
        200,
        body: '{"url":"wss://x","token":"j","room":"r","starts_enabled":false}',
        transport: FakeTransport(),
      );
      await voice.join();
      expect(voice.state, VoiceState.connected);
    });

    test('an under-13 account is told plainly, not shown a dead button',
        () async {
      final voice = controllerFor(403, body: '{"error":"voice_not_permitted"}');
      await voice.join();
      expect(voice.state, VoiceState.notPermitted);
      expect(voice.isAvailable, isFalse);
      expect(voice.detail, contains('age group'));
    });

    test('the kill switch reads differently from not being set up', () async {
      // "Switched off right now" and "never configured" mean different things
      // to whoever is reading the screen.
      final off = controllerFor(503, body: '{"error":"voice_disabled"}');
      await off.join();
      expect(off.state, VoiceState.killSwitched);

      final absent = controllerFor(503, body: '{"error":"voice_not_configured"}');
      await absent.join();
      expect(absent.state, VoiceState.notConfigured);
    });

    test('a grant with no transport is honest about it', () async {
      // This is the current state of the app: the server can mint a token but
      // nothing can carry the audio yet.
      final voice = controllerFor(200);
      await voice.join();
      expect(voice.state, VoiceState.notConfigured);
      expect(voice.isAvailable, isFalse);
    });

    test('an unreachable server can be retried', () async {
      final voice = controllerFor(200, throwing: Exception('offline'));
      await voice.join();
      expect(voice.state, VoiceState.failed);
      expect(voice.isAvailable, isTrue, reason: 'the button stays, saying retry');
    });
  });

  group('push to talk', () {
    test('opens and closes the microphone', () async {
      final transport = FakeTransport();
      final voice = controllerFor(
        200,
        body: '{"url":"w","token":"t","room":"r","starts_enabled":false}',
        transport: transport,
      );
      await voice.join();

      await voice.setTransmitting(true);
      expect(transport.micOn, isTrue);
      expect(voice.state, VoiceState.transmitting);

      await voice.setTransmitting(false);
      expect(transport.micOn, isFalse);
      expect(voice.state, VoiceState.connected);
    });

    test('does nothing before joining', () async {
      final transport = FakeTransport();
      final voice = controllerFor(200, transport: transport);
      await voice.setTransmitting(true);
      expect(transport.micOn, isFalse, reason: 'there is no room to talk into');
    });

    test('muting the opponent reaches the transport', () async {
      final transport = FakeTransport();
      final voice = controllerFor(200, transport: transport);
      await voice.join();
      await voice.setOpponentMuted(true);
      expect(voice.opponentMuted, isTrue);
      expect(transport.opponentMuted, isTrue);
    });
  });

  group('the bar', () {
    Widget wrap(VoiceController voice) => MaterialApp(
          home: Scaffold(
            body: VoiceBar(controller: voice, onReport: () {}, onBlock: () {}),
          ),
        );

    testWidgets('says it is connecting rather than asking to be switched on',
        (tester) async {
      // Voice connects on its own when a game starts, so there is nothing to
      // ask for — a button both players are each waiting for the other to
      // press is a button nobody presses.
      await tester.pumpWidget(
          wrap(controllerFor(200, transport: FakeTransport())));
      await tester.pumpAndSettle();
      expect(find.text('Connecting voice…'), findsOneWidget);
      expect(find.text('Turn on voice chat'), findsNothing);
    });

    testWidgets('shows the microphone toggle once connected', (tester) async {
      final voice = controllerFor(
        200,
        body: '{"url":"w","token":"t","room":"r","starts_enabled":false}',
        transport: FakeTransport(),
      );
      await voice.join();
      await tester.pumpWidget(wrap(voice));
      await tester.pumpAndSettle();
      expect(find.text('Mic off'), findsOneWidget);
      expect(find.text('Opponent'), findsOneWidget);
    });

    testWidgets('the microphone latches on and off rather than being held',
        (tester) async {
      // Holding a button down is fine when talking is all your hand is doing.
      // Here the same hand has to drag pieces, and it cannot do both.
      final voice = controllerFor(
        200,
        body: '{"url":"w","token":"t","room":"r","starts_enabled":false}',
        transport: FakeTransport(),
      );
      await voice.join();
      await tester.pumpWidget(wrap(voice));
      await tester.pumpAndSettle();

      await tester.tap(find.text('Mic off'));
      await tester.pumpAndSettle();
      expect(find.text('Mic on'), findsOneWidget,
          reason: 'a tap should leave it on, not need holding');

      await tester.tap(find.text('Mic on'));
      await tester.pumpAndSettle();
      expect(find.text('Mic off'), findsOneWidget);
    });

    testWidgets('explains itself instead of showing a dead button',
        (tester) async {
      final voice = controllerFor(403, body: '{"error":"voice_not_permitted"}');
      await voice.join();
      await tester.pumpWidget(wrap(voice));
      await tester.pumpAndSettle();

      expect(find.textContaining('age group'), findsOneWidget);
      expect(find.text('Mic off'), findsNothing);
    });

    testWidgets('block and report are available even without voice',
        (tester) async {
      // Both stores require them wherever people can reach each other, and
      // being matched at all already qualifies.
      final voice = controllerFor(503, body: '{"error":"voice_not_configured"}');
      await voice.join();
      await tester.pumpWidget(wrap(voice));
      await tester.pumpAndSettle();

      await tester.tap(find.byTooltip('Block or report'));
      await tester.pumpAndSettle();
      expect(find.text('Block this player'), findsOneWidget);
      expect(find.text('Report'), findsOneWidget);
    });
  });
}
