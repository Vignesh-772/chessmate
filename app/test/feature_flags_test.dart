import 'dart:convert';

import 'package:chessmate/core/auth/auth_client.dart';
import 'package:chessmate/core/config/app_config.dart';
import 'package:chessmate/core/config/config_client.dart';
import 'package:chessmate/core/config/remote_config_source.dart';
import 'package:chessmate/core/storage/game_store.dart';
import 'package:chessmate/features/engine/difficulty.dart';
import 'package:chessmate/features/home/home_page.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A config client holding exactly the given flags and ladder.
Future<ConfigClient> configWith({
  Map<String, bool> flags = const {},
  List<Map<String, dynamic>>? difficulty,
}) async {
  final document = {
    'config_version': 7,
    'min_supported_build': {'android': 0, 'ios': 0},
    'latest_build': {'android': 1, 'ios': 1},
    'update': {'mode': 'none'},
    'maintenance': {'active': false},
    'flags': flags,
    'time_controls': ['3+2', '5+0'],
    'difficulty': difficulty,
  };
  SharedPreferences.setMockInitialValues({
    'app_config_cache': jsonEncode(document),
  });
  final client = ConfigClient(
    baseUrl: 'https://example.invalid',
    buildNumber: 1,
    platform: TargetPlatformKind.android,
    httpClient: MockClient((_) async => throw Exception('offline')),
  );
  await client.loadCache();
  return client;
}

Future<void> pumpHome(WidgetTester tester, ConfigClient config) async {
  await tester.pumpWidget(
    MaterialApp(
      home: HomePage(
        auth: AuthClient(
          baseUrl: 'https://example.invalid',
          httpClient: MockClient((_) async => throw Exception('offline')),
        ),
        apiBaseUrl: 'https://example.invalid',
        config: config,
      ),
    ),
  );
  for (var i = 0; i < 12; i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  ladderRoundTripTests();
  remoteConfigSourceTests();
  configSourceSwitchTests();

  group('the flag contract', () {
    test('an unknown flag is on', () {
      // A client asking about a feature the server has never heard of is a
      // NEWER client. Defaulting off would break the newest release every time
      // config lagged a deploy.
      const config = AppConfig.fallback;
      expect(config.flag('a_feature_shipped_today'), isTrue);
    });

    test('the client and server name the same features', () {
      // Both lists are hand-written, in different languages. This is the only
      // thing standing between them and a flag that silently does nothing.
      // `knownFeatures` is what the Remote Config source enumerates, so a
      // name missing from it is a switch that silently does nothing.
      final clientNames = knownFeatures.toSet();
      // Mirrors `flag::ALL` in crates/server/src/config.rs.
      const serverNames = {
        'online',
        'rooms',
        'tournaments',
        'leaderboard',
        'voice',
        'ratings',
        'game_sync',
        'push',
        'puzzles',
        'tutorial',
        'analysis',
        'hot_seat',
        'offline',
        'eval_bar',
      };
      expect(clientNames, serverNames);
    });
  });

  group('switching features off', () {
    testWidgets('hides the tutorial, puzzles and hot seat', (tester) async {
      final config = await configWith(flags: {
        Feature.tutorial: false,
        Feature.puzzles: false,
        Feature.hotSeat: false,
      });
      await pumpHome(tester, config);
      await tester.drag(find.byType(CustomScrollView), const Offset(0, -600));
      await tester.pump();

      expect(find.text('How to play'), findsNothing);
      expect(find.text('Daily puzzle'), findsNothing);
      expect(find.text('Two players'), findsNothing);
    });

    testWidgets('leaves them alone when they are on', (tester) async {
      final config = await configWith(flags: {});
      await pumpHome(tester, config);
      await tester.drag(find.byType(CustomScrollView), const Offset(0, -600));
      await tester.pump();

      expect(find.text('Daily puzzle'), findsOneWidget);
      expect(find.text('Two players'), findsOneWidget);
    });

    testWidgets('a brand-new device is pointed at the course', (tester) async {
      // The course sat in a chip near the bottom of a page whose top half is a
      // board and a Play button. Somebody who does not know how a knight moves
      // does not scroll looking for a lesson.
      final config = await configWith(flags: {});
      await pumpHome(tester, config);

      expect(find.text('New to chess?'), findsOneWidget);
    });

    testWidgets('and stops being pointed at it once they have played',
        (tester) async {
      // The nudge is for the first minute, not for every launch.
      final config = await configWith(flags: {});
      SharedPreferences.setMockInitialValues({
        'games_finished': jsonEncode([
          {
            'id': 'a',
            'opponent': 'computer',
            'level': 2,
            'outcome': 'win',
            'termination': 'checkmate',
            'moves': 'e2e4 e7e5',
            'ply_count': 2,
            'played_white': true,
            'played_at': '2026-08-01T00:00:00Z',
            'synced': false,
          }
        ]),
      });
      GameStore.instance.resetForTesting();
      await pumpHome(tester, config);

      expect(find.text('New to chess?'), findsNothing);
    });

    testWidgets('takes the computer opponent away without emptying the tab',
        (tester) async {
      // The switch has to take the opponent, the side picker, the Play button
      // and any half-played game together: a Play button above a hidden
      // opponent, or an offer to resume a game that can no longer be resumed,
      // is worse than either the feature or its absence.
      final config = await configWith(flags: {Feature.offline: false});
      await pumpHome(tester, config);

      expect(find.text('Play'), findsNothing);
      // The rest of the offline half is untouched.
      await tester.drag(find.byType(CustomScrollView), const Offset(0, -600));
      await tester.pump();
      expect(find.text('Daily puzzle'), findsOneWidget);
    });

    testWidgets('hides rooms and arenas but keeps quick pair', (tester) async {
      final config = await configWith(flags: {
        Feature.rooms: false,
        Feature.tournaments: false,
      });
      await pumpHome(tester, config);
      await tester.tap(find.text('Online'));
      for (var i = 0; i < 12; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }

      expect(find.text('Create a room'), findsNothing);
      expect(find.text('ARENAS'), findsNothing);
      expect(find.text('QUICK PAIR'), findsOneWidget);
    });

    testWidgets('takes the whole online tab away when nothing is left',
        (tester) async {
      // A tab bar with one tab is a label pretending to be a control.
      final config = await configWith(flags: {
        Feature.online: false,
        Feature.rooms: false,
        Feature.tournaments: false,
        Feature.leaderboard: false,
      });
      await pumpHome(tester, config);

      expect(find.text('Online'), findsNothing);
      expect(find.text('Offline'), findsNothing);
      // ...and the offline half is still fully there.
      expect(find.text('Play'), findsOneWidget);
    });
  });

  group('the served difficulty ladder', () {
    testWidgets('is used in place of the compiled-in one', (tester) async {
      // The whole point of serving it: rebalancing the rungs must not need a
      // release.
      final config = await configWith(difficulty: [
        {
          'level': 1,
          'name': 'Rebalanced',
          'description': 'Served from config, not compiled in.',
          'target_elo': 1234,
          'search_depth': 2,
          'move_time_ms': null,
          'max_nodes': 5000,
          'blunder_rate': 0.1,
          'max_blunder_cp': 400,
          'candidate_moves': 99,
          'min_think_ms': 100,
          'max_think_ms': 400,
        },
      ]);
      await pumpHome(tester, config);

      expect(find.text('Rebalanced'), findsOneWidget);
      expect(find.textContaining('1234'), findsOneWidget);
    });

    testWidgets('a malformed ladder falls back rather than breaking the game',
        (tester) async {
      final config = await configWith(difficulty: [
        {'level': 1, 'nonsense': true},
      ]);
      await pumpHome(tester, config);

      // The compiled-in ladder, unharmed.
      expect(find.text('Play'), findsOneWidget);
      expect(find.textContaining('Level'), findsOneWidget);
    });
  });
}

/// The ladder has to survive being exported to config and served back.
void ladderRoundTripTests() {
  test('the ladder round-trips through config without losing anything', () {
    final original = DifficultyLadder.defaults();
    final back = DifficultyLadder.fromJson(
      jsonDecode(jsonEncode(original.toJson())) as List<dynamic>,
    );

    expect(back.levels.length, original.levels.length);
    for (var i = 0; i < original.levels.length; i++) {
      final a = original.levels[i];
      final b = back.levels[i];
      expect(b.level, a.level);
      expect(b.name, a.name);
      expect(b.description, a.description,
          reason: 'the description is the one line that says what a rung is '
              'like to play, and it was being dropped on export');
      expect(b.targetElo, a.targetElo);
      expect(b.blunderRate, a.blunderRate);
      expect(b.maxBlunderCentipawns, a.maxBlunderCentipawns);
      expect(b.limits.depth, a.limits.depth);
      expect(b.limits.maxNodes, a.limits.maxNodes);
      expect(b.limits.moveTime, a.limits.moveTime);
      expect(b.minThinkTime, a.minThinkTime);
      expect(b.maxThinkTime, a.maxThinkTime);
    }
  });
}

/// Reading configuration straight from Firebase rather than from the server.
void remoteConfigSourceTests() {
  group('the Remote Config source', () {
    test('names every feature it has to enumerate', () {
      // A feature missing from knownFeatures gets no `flag_` parameter read,
      // so its console switch would silently do nothing.
      expect(knownFeatures.toSet().length, knownFeatures.length,
          reason: 'no duplicates');
      expect(knownFeatures, contains(Feature.rooms));
      expect(knownFeatures, contains(Feature.evalBar));
    });

    test('is not the default, because it costs a fetch per install', () {
      // The server path gets the same values through one server-side fetch for
      // the whole userbase; this one is per device per interval.
      final client = ConfigClient(
        baseUrl: 'https://example.invalid',
        buildNumber: 1,
        platform: TargetPlatformKind.android,
        httpClient: MockClient((_) async => throw Exception('offline')),
      );
      expect(client.source, ConfigSource.server);
    });

    test('with Firebase absent it keeps whatever it already had', () async {
      // Remote Config not being available must not empty the document.
      SharedPreferences.setMockInitialValues({});
      final client = ConfigClient(
        baseUrl: 'https://example.invalid',
        buildNumber: 1,
        platform: TargetPlatformKind.android,
        source: ConfigSource.firebase,
        remote: RemoteConfigSource(),
        httpClient: MockClient((_) async => throw Exception('offline')),
      );
      await client.refresh();

      expect(client.config.flag(Feature.rooms), isTrue);
      expect(client.gate, GateDecision.allowed,
          reason: 'a config outage must never lock anybody out');
    });
  });
}

/// The console decides where configuration comes from, and can change its mind
/// while the app is running.
void configSourceSwitchTests() {
  group('choosing where config comes from', () {
    test('the build-time value is only a fallback', () {
      // With no Remote Config to ask — a device with no Play Services — the
      // compiled-in preference is what is left, and it has to still work.
      final client = ConfigClient(
        baseUrl: 'https://example.invalid',
        buildNumber: 1,
        platform: TargetPlatformKind.android,
        httpClient: MockClient((_) async => throw Exception('offline')),
      );
      expect(client.source, ConfigSource.server);
      expect(client.effectiveSource, isNull,
          reason: 'nothing has been decided until the first refresh');
    });

    test('the switch is read from the console, not from the server', () {
      // The reason it lives in Remote Config: moving traffic off a server that
      // is having a bad day must not require asking that server.
      const forServer = ['server', 'backend', 'SERVER', ' Server '];
      const forRemote = ['remote', 'firebase', 'remote_config'];
      for (final raw in forServer) {
        expect(configSourceFromName(raw), ConfigSource.server, reason: raw);
      }
      for (final raw in forRemote) {
        expect(configSourceFromName(raw), ConfigSource.firebase, reason: raw);
      }
    });

    test('a value nobody recognises falls back rather than guessing', () {
      // A typo in the console must not decide where config comes from.
      expect(configSourceFromName('yes'), isNull);
      expect(configSourceFromName(''), isNull);
      expect(configSourceFromName(null), isNull);
    });
  });
}
