import 'dart:convert';

import 'package:chessmate/core/config/app_config.dart';
import 'package:chessmate/core/config/config_client.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A real response captured from the server, so this test fails if the two
/// sides of the wire drift apart.
const serverResponse = '''
{
  "config_version": 184,
  "min_supported_build": {"android": 1420, "ios": 1418},
  "latest_build": {"android": 1461, "ios": 1461},
  "update": {
    "mode": "optional",
    "title": "Faster matchmaking",
    "body": "Queue times cut in half.",
    "nag_interval_hours": 72,
    "max_nags": 3
  },
  "maintenance": {"active": false},
  "flags": {"voice": true, "ranked": false, "puzzles": true, "premove": true},
  "time_controls": ["1+0", "3+2", "5+0", "10+0", "15+10"],
  "difficulty": null
}
''';

ConfigClient clientReturning(
  int status, {
  String body = serverResponse,
  Map<String, String> headers = const {},
  int build = 1500,
  Object? throwing,
}) =>
    ConfigClient(
      baseUrl: 'https://example.invalid',
      buildNumber: build,
      platform: TargetPlatformKind.android,
      httpClient: MockClient((_) async {
        if (throwing != null) throw throwing;
        return http.Response(body, status, headers: headers);
      }),
    );

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() => SharedPreferences.setMockInitialValues({}));

  group('parsing', () {
    test('reads a real server document', () {
      final config =
          AppConfig.fromJson(jsonDecode(serverResponse) as Map<String, dynamic>);
      expect(config.configVersion, 184);
      expect(config.minSupportedBuild.android, 1420);
      expect(config.minSupportedBuild.ios, 1418);
      expect(config.update.mode, UpdateMode.optional);
      expect(config.flag('ranked'), isFalse);
      expect(config.timeControls, contains('3+2'));
    });

    test('an unknown flag defaults on', () {
      final config =
          AppConfig.fromJson(jsonDecode(serverResponse) as Map<String, dynamic>);
      expect(config.flag('a_feature_shipped_today'), isTrue,
          reason: 'a client that knows a flag the server does not is NEWER');
    });

    test('a truncated document still yields something usable', () {
      final config = AppConfig.fromJson(jsonDecode('{}') as Map<String, dynamic>);
      expect(config.minSupportedBuild.android, 0);
      expect(gateFor(config, TargetPlatformKind.android, 1),
          GateDecision.allowed,
          reason: 'a malformed config must never lock anyone out');
    });

    test('round-trips through the cache format', () {
      final config =
          AppConfig.fromJson(jsonDecode(serverResponse) as Map<String, dynamic>);
      final back = AppConfig.fromJson(
          jsonDecode(jsonEncode(config.toJson())) as Map<String, dynamic>);
      expect(back.configVersion, config.configVersion);
      expect(back.flag('ranked'), isFalse);
      expect(back.update.title, 'Faster matchmaking');
    });
  });

  group('the gate', () {
    final config =
        AppConfig.fromJson(jsonDecode(serverResponse) as Map<String, dynamic>);

    test('blocks a build below the floor', () {
      expect(gateFor(config, TargetPlatformKind.android, 1419),
          GateDecision.updateRequired);
      expect(gateFor(config, TargetPlatformKind.android, 1420),
          GateDecision.allowed);
    });

    test('uses each platform\'s own floor', () {
      expect(gateFor(config, TargetPlatformKind.ios, 1419), GateDecision.allowed);
      expect(gateFor(config, TargetPlatformKind.android, 1419),
          GateDecision.updateRequired);
    });

    test('the compiled-in fallback lets everyone in', () {
      expect(gateFor(AppConfig.fallback, TargetPlatformKind.ios, 0),
          GateDecision.allowed);
    });
  });

  group('fetching', () {
    test('a 200 is applied and cached', () async {
      final client = clientReturning(200, headers: {'etag': '"abc"'});
      await client.refresh();
      expect(client.config.configVersion, 184);
      expect(client.isFresh, isTrue);

      final prefs = await SharedPreferences.getInstance();
      expect(prefs.getString('app_config_cache'), isNotNull);
      expect(prefs.getString('app_config_etag'), '"abc"');
    });

    test('a 426 is believed even when our own copy says otherwise', () async {
      // The server is the authority. A client whose cached floor says it is
      // fine must still accept being refused.
      final client = clientReturning(426, body: '{}', build: 9999);
      await client.refresh();
      expect(client.gate, GateDecision.updateRequired);
    });

    test('a 503 reports maintenance', () async {
      final client = clientReturning(503, body: '{}');
      await client.refresh();
      expect(client.gate, GateDecision.maintenance);
    });

    test('a network failure keeps the previous configuration', () async {
      SharedPreferences.setMockInitialValues({
        'app_config_cache': jsonEncode(
            AppConfig.fromJson(jsonDecode(serverResponse) as Map<String, dynamic>)
                .toJson()),
      });
      final client = clientReturning(200, throwing: Exception('no network'));
      await client.loadCache();
      expect(client.config.configVersion, 184);

      await client.refresh();
      expect(client.config.configVersion, 184,
          reason: 'a config outage must not be the reason somebody cannot play');
      expect(client.isFresh, isFalse);
    });

    test('with no cache and no network, the app still runs', () async {
      final client = clientReturning(200, throwing: Exception('no network'));
      await client.loadCache();
      await client.refresh();
      expect(client.gate, GateDecision.allowed);
      expect(client.config.timeControls, isNotEmpty);
    });

    test('a 304 leaves the cached document in place', () async {
      SharedPreferences.setMockInitialValues({
        'app_config_cache': jsonEncode(
            AppConfig.fromJson(jsonDecode(serverResponse) as Map<String, dynamic>)
                .toJson()),
        'app_config_etag': '"abc"',
      });
      final client = clientReturning(304, body: '');
      await client.loadCache();
      await client.refresh();
      expect(client.config.configVersion, 184);
      expect(client.isFresh, isTrue);
    });
  });

  group('the optional-update nag', () {
    test('is capped and snoozed', () async {
      // Above the floor (1420) but behind the latest (1461) — the only state
      // in which an optional nag makes sense.
      final client = clientReturning(200, build: 1430);
      await client.refresh();
      final now = DateTime(2026, 5, 1, 12);

      expect(await client.shouldNagAboutUpdate(now), isTrue);
      expect(await client.shouldNagAboutUpdate(now.add(const Duration(hours: 1))),
          isFalse,
          reason: 'inside the snooze window');

      // Past the window, twice more, then never again.
      expect(await client.shouldNagAboutUpdate(now.add(const Duration(hours: 80))),
          isTrue);
      expect(
          await client.shouldNagAboutUpdate(now.add(const Duration(hours: 200))),
          isTrue);
      expect(
          await client.shouldNagAboutUpdate(now.add(const Duration(hours: 400))),
          isFalse,
          reason: 'three nags is the cap');
    });

    test('does not nag a build that is already current', () async {
      final client = clientReturning(200, build: 1461);
      await client.refresh();
      expect(await client.shouldNagAboutUpdate(DateTime(2026, 5, 1)), isFalse);
    });
  });
}
