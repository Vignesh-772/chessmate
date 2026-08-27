import 'dart:convert';

import 'package:chessmate/features/home/online_tab.dart';
import 'package:chessmate/features/rooms/rooms.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

RoomsClient clientAnswering(int status, String body) => RoomsClient(
      baseUrl: 'https://example.invalid',
      accessToken: 'token',
      httpClient: MockClient((_) async => http.Response(body, status)),
    );

const claimed = '''
{"id":"r1","code":"G3HMS","host_id":"h1","host_name":"Host",
 "time_control":"5+0","rated":false,"status":"started","started":true}
''';

/// Pumps a sheet on top of a marker page, so a stray pop is visible.
Future<void> pumpSheet(WidgetTester tester, Widget sheet) async {
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => Column(
            children: [
              const Text('LOBBY'),
              TextButton(
                onPressed: () => showModalBottomSheet<void>(
                  context: context,
                  builder: (_) => sheet,
                ),
                child: const Text('open'),
              ),
            ],
          ),
        ),
      ),
    ),
  );
  await tester.tap(find.text('open'));
  await tester.pumpAndSettle();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('joining a private room', () {
    testWidgets('the sheet does not navigate when the room is claimed',
        (tester) async {
      // This is the whole bug. The sheet used to pop itself when the HTTP
      // response returned — but the socket's match_found usually arrives
      // FIRST, so the screen behind had already closed the sheet and pushed
      // the game, and this pop popped the GAME. The host never hit it, because
      // the host's sheet has no pop to race with, which is exactly why only
      // the guest could not get in.
      await pumpSheet(
        tester,
        JoinRoomSheet(client: clientAnswering(200, claimed)),
      );

      await tester.enterText(find.byType(TextField), 'G3HMS');
      await tester.tap(find.text('Join'));
      await tester.pumpAndSettle();

      expect(
        find.byType(JoinRoomSheet),
        findsOneWidget,
        reason: 'navigation belongs to the screen that owns the socket',
      );
      expect(find.text('Starting…'), findsOneWidget,
          reason: 'and it should say what is happening');
    });

    testWidgets('a bad code is explained and the sheet stays open',
        (tester) async {
      await pumpSheet(
        tester,
        JoinRoomSheet(
          client: clientAnswering(
            404,
            jsonEncode({
              'error': 'no_such_room',
              'message': 'that code is not open',
            }),
          ),
        ),
      );

      await tester.enterText(find.byType(TextField), 'XXXXX');
      await tester.tap(find.text('Join'));
      await tester.pumpAndSettle();

      expect(find.textContaining('not open'), findsOneWidget);
      expect(find.byType(JoinRoomSheet), findsOneWidget);
      expect(find.text('Join'), findsOneWidget,
          reason: 'and can be tried again');
    });

    testWidgets('a too-short code is refused before asking the server',
        (tester) async {
      await pumpSheet(
        tester,
        JoinRoomSheet(
          client: RoomsClient(
            baseUrl: 'https://example.invalid',
            accessToken: 'token',
            httpClient: MockClient((request) async {
              fail('should not have asked the server about ${request.url}');
            }),
          ),
        ),
      );

      await tester.enterText(find.byType(TextField), 'AB');
      await tester.tap(find.text('Join'));
      await tester.pumpAndSettle();
      expect(find.textContaining('five characters'), findsOneWidget);
    });
  });
}
