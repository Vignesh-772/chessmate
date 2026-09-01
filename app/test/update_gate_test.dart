import 'dart:convert';
import 'dart:io' as io;

import 'package:chessmate/core/config/app_config.dart';
import 'package:chessmate/core/config/config_client.dart';
import 'package:chessmate/features/update/update_gate.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

ConfigClient clientFor(int status, {String body = '{}'}) => ConfigClient(
      baseUrl: 'https://example.invalid',
      buildNumber: 100,
      platform: TargetPlatformKind.android,
      httpClient: MockClient((_) async => http.Response(body, status)),
    );

Widget gated(ConfigClient config) => MaterialApp(
      home: UpdateGate(
        config: config,
        onOpenStore: () async {},
        child: const Scaffold(body: Center(child: Text('the app'))),
      ),
    );

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() => SharedPreferences.setMockInitialValues({}));

  test('the Play listing is the one this app is actually published under', () {
    // The forced-update screen has exactly one button, and it pointed at
    // `com.chessmate.chessmate` — a listing that does not exist. Somebody shut
    // out of online play tapped Get the update and Play told them the app was
    // not found, which reads as the app having been pulled.
    //
    // Gradle owns the id, so read it from Gradle rather than trusting two
    // strings to stay equal.
    final gradle =
        io.File('android/app/build.gradle.kts').readAsStringSync();
    final applicationId = RegExp(r'applicationId\s*=\s*"([^"]+)"')
        .firstMatch(gradle)
        ?.group(1);

    expect(applicationId, isNotNull,
        reason: 'no applicationId found in build.gradle.kts');
    expect(androidApplicationId, applicationId,
        reason: 'the store link is built from this, and a wrong id sends '
            'everybody who is blocked to a Play page that does not exist');
  });

  testWidgets('an allowed build sees the app and nothing else', (tester) async {
    final config = clientFor(200, body: jsonEncode(AppConfig.fallback.toJson()));
    await config.refresh();
    await tester.pumpWidget(gated(config));
    await tester.pumpAndSettle();

    expect(find.text('the app'), findsOneWidget);
    expect(find.text('Keep playing offline'), findsNothing);
  });

  testWidgets('a refused build is blocked but can still play offline',
      (tester) async {
    final config = clientFor(426);
    await config.refresh();
    await tester.pumpWidget(gated(config));
    await tester.pumpAndSettle();

    expect(find.text('Time to update'), findsOneWidget);
    expect(find.text('the app'), findsNothing);

    // The escape hatch is the point. Blocking a saved game because a version
    // wall fired is a one-star review, and a deserved one.
    await tester.tap(find.text('Keep playing offline'));
    await tester.pumpAndSettle();
    expect(find.text('the app'), findsOneWidget);
  });

  testWidgets('maintenance says so, and offers no update button',
      (tester) async {
    final config = clientFor(503);
    await config.refresh();
    await tester.pumpWidget(gated(config));
    await tester.pumpAndSettle();

    expect(find.textContaining('lie-down'), findsOneWidget);
    expect(find.text('Get the update'), findsNothing,
        reason: 'there is no update to get; the server is down');
    expect(find.text('Keep playing offline'), findsOneWidget);
  });

  testWidgets('the server\'s own copy supplies the wording', (tester) async {
    final config = clientFor(
      200,
      body: jsonEncode({
        'min_supported_build': {'android': 500, 'ios': 500},
        'update': {
          'mode': 'forced',
          'title': 'Please update ChessMate',
          'body': 'Online play needs a newer version.',
          'nag_interval_hours': 72,
          'max_nags': 3,
        },
      }),
    );
    await config.refresh();
    await tester.pumpWidget(gated(config));
    await tester.pumpAndSettle();

    expect(find.text('Please update ChessMate'), findsOneWidget);
    expect(find.text('Online play needs a newer version.'), findsOneWidget);
  });
}
