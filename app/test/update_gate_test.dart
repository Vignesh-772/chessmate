import 'dart:async';
import 'dart:convert';
import 'dart:io' as io;

import 'package:chessmate/core/config/app_config.dart';
import 'package:chessmate/core/config/config_client.dart';
import 'package:chessmate/features/update/play_update.dart';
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
  updatePolicyTests();
  playUpdateTests();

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

/// A stand-in for Play, which refuses to do anything at all in a test.
class FakePlay implements PlayUpdates {
  FakePlay({
    this.available = true,
    this.immediateAllowed = true,
    this.flexibleAllowed = true,
  });

  final bool available;
  final bool immediateAllowed;
  final bool flexibleAllowed;

  int checks = 0;
  int immediates = 0;
  int flexibles = 0;
  int completes = 0;

  final _downloads = StreamController<void>.broadcast();

  void finishDownload() => _downloads.add(null);

  @override
  Future<PlayUpdateState> check() async {
    checks++;
    return PlayUpdateState(
      available: available,
      immediateAllowed: immediateAllowed,
      flexibleAllowed: flexibleAllowed,
    );
  }

  @override
  Future<bool> immediate() async {
    immediates++;
    return true;
  }

  @override
  Future<bool> flexible() async {
    flexibles++;
    return true;
  }

  @override
  Future<void> complete() async => completes++;

  @override
  Stream<void> get downloaded => _downloads.stream;
}

AppConfig configWith({
  UpdateMode mode = UpdateMode.none,
  int floor = 0,
  int latest = 1,
  int maxNags = 3,
  int nagIntervalHours = 72,
}) =>
    AppConfig(
      configVersion: 9,
      minSupportedBuild: BuildFloor(android: floor, ios: floor),
      latestBuild: BuildFloor(android: latest, ios: latest),
      update: UpdatePrompt(
        mode: mode,
        title: '',
        body: '',
        nagIntervalHours: nagIntervalHours,
        maxNags: maxNags,
      ),
      maintenance: const Maintenance(active: false),
      flags: const {},
      timeControls: const ['3+2'],
    );

final _now = DateTime(2026, 9, 2, 10);

/// Which of Play's two flows to run, and whether to run one at all.
void updatePolicyTests() {
  group('how hard to push an update', () {
    UpdateUrgency urgency(
      AppConfig config, {
      int build = 100,
      int nags = 0,
      DateTime? lastNag,
    }) =>
        urgencyFor(
          config: config,
          platform: TargetPlatformKind.android,
          build: build,
          nagsSoFar: nags,
          lastNagAt: lastNag,
          now: _now,
        );

    test('below the floor is immediate, whatever the mode says', () {
      // The floor is enforcement, not preference: the server will not talk to
      // this build, so there is nothing to negotiate.
      expect(
        urgency(configWith(mode: UpdateMode.none, floor: 200)),
        UpdateUrgency.immediate,
      );
    });

    test('forced is immediate even on the newest build', () {
      expect(
        urgency(configWith(mode: UpdateMode.forced)),
        UpdateUrgency.immediate,
      );
    });

    test('optional is flexible when there is something newer', () {
      expect(
        urgency(configWith(mode: UpdateMode.optional, latest: 120)),
        UpdateUrgency.flexible,
      );
    });

    test('optional says nothing when they already have the newest build', () {
      // Otherwise everybody on the current build is nagged to install the
      // current build, which is the fastest way to teach people to ignore the
      // prompt.
      expect(
        urgency(configWith(mode: UpdateMode.optional, latest: 100)),
        UpdateUrgency.none,
      );
    });

    test('optional stops once the nag budget is spent', () {
      final config = configWith(
        mode: UpdateMode.optional,
        latest: 120,
        maxNags: 3,
      );
      expect(urgency(config, nags: 2), UpdateUrgency.flexible);
      expect(urgency(config, nags: 3), UpdateUrgency.none);
    });

    test('optional waits out the interval between asks', () {
      final config = configWith(
        mode: UpdateMode.optional,
        latest: 120,
        nagIntervalHours: 72,
      );
      expect(
        urgency(config, lastNag: _now.subtract(const Duration(hours: 71))),
        UpdateUrgency.none,
      );
      expect(
        urgency(config, lastNag: _now.subtract(const Duration(hours: 73))),
        UpdateUrgency.flexible,
      );
    });

    test('none means none', () {
      expect(
        urgency(configWith(mode: UpdateMode.none, latest: 120)),
        UpdateUrgency.none,
      );
    });

    test('a forced update is never limited by the nag budget', () {
      // The budget exists to stop us pestering somebody about a version they
      // can perfectly well keep using. That reasoning does not apply here.
      expect(
        urgency(
          configWith(mode: UpdateMode.forced, maxNags: 1),
          nags: 99,
          lastNag: _now,
        ),
        UpdateUrgency.immediate,
      );
    });
  });
}

/// The gate driving Play, and Play driving the gate.
void playUpdateTests() {
  ConfigClient clientHolding(AppConfig config, {int build = 100}) {
    SharedPreferences.setMockInitialValues({
      'app_config_cache': jsonEncode(config.toJson()),
    });
    return ConfigClient(
      baseUrl: 'https://example.invalid',
      buildNumber: build,
      platform: TargetPlatformKind.android,
      httpClient: MockClient((_) async => throw Exception('offline')),
    );
  }

  Future<void> pump(
    WidgetTester tester,
    ConfigClient config,
    FakePlay play,
  ) async {
    await config.loadCache();
    await tester.pumpWidget(MaterialApp(
      home: UpdateGate(
        config: config,
        playUpdates: play,
        now: () => _now,
        onOpenStore: () async {},
        child: const Scaffold(body: Center(child: Text('the app'))),
      ),
    ));
    await tester.pumpAndSettle();
  }

  group('Play in-app updates', () {
    setUp(() => UpdateNags.instance.resetForTesting());

    testWidgets('a forced config runs the immediate flow', (tester) async {
      final play = FakePlay();
      await pump(tester, clientHolding(configWith(mode: UpdateMode.forced)), play);

      expect(play.immediates, 1);
      expect(play.flexibles, 0);
    });

    testWidgets('an optional config runs the flexible flow', (tester) async {
      final play = FakePlay();
      await pump(
        tester,
        clientHolding(configWith(mode: UpdateMode.optional, latest: 120)),
        play,
      );

      expect(play.flexibles, 1);
      expect(play.immediates, 0);
      expect(UpdateNags.instance.countFor(100), 1,
          reason: 'somebody who dismisses it has still been asked');
    });

    testWidgets('falls back to flexible when Play refuses the blocking flow',
        (tester) async {
      // Getting the bytes down is strictly better than doing nothing, and the
      // floor still holds them out of online play meanwhile.
      final play = FakePlay(immediateAllowed: false);
      await pump(tester, clientHolding(configWith(mode: UpdateMode.forced)), play);

      expect(play.immediates, 0);
      expect(play.flexibles, 1);
    });

    testWidgets('does nothing at all when Play has nothing', (tester) async {
      // Every developer build, every CI artifact, and anything sideloaded.
      final play = FakePlay(available: false);
      await pump(tester, clientHolding(configWith(mode: UpdateMode.forced)), play);

      expect(play.checks, 1);
      expect(play.immediates, 0);
      expect(play.flexibles, 0);
      expect(find.text('the app'), findsOneWidget,
          reason: 'a Play refusal must never stand between somebody and a game');
    });

    testWidgets('offers a restart once a flexible download finishes',
        (tester) async {
      final play = FakePlay();
      await pump(
        tester,
        clientHolding(configWith(mode: UpdateMode.optional, latest: 120)),
        play,
      );
      expect(find.textContaining('ready to install'), findsNothing);

      play.finishDownload();
      await tester.pumpAndSettle();

      expect(find.textContaining('ready to install'), findsOneWidget);
      await tester.tap(find.text('Restart'));
      await tester.pumpAndSettle();
      expect(play.completes, 1);
    });

    testWidgets('the restart bar can be dismissed mid-game', (tester) async {
      // This is the flexible flow. Interrupting a game to install something is
      // the opposite of what flexible means.
      final play = FakePlay();
      await pump(
        tester,
        clientHolding(configWith(mode: UpdateMode.optional, latest: 120)),
        play,
      );
      play.finishDownload();
      await tester.pumpAndSettle();

      await tester.tap(find.byTooltip('Not now'));
      await tester.pumpAndSettle();

      expect(find.textContaining('ready to install'), findsNothing);
      expect(play.completes, 0);
    });

    testWidgets('asks Play once, not once per frame', (tester) async {
      // The gate rebuilds behind a running clock; a check per rebuild is a
      // Play round trip per frame.
      final play = FakePlay();
      final config =
          clientHolding(configWith(mode: UpdateMode.optional, latest: 120));
      await pump(tester, config, play);
      await tester.pump(const Duration(seconds: 1));
      await tester.pump(const Duration(seconds: 1));

      expect(play.checks, 1);
      expect(play.flexibles, 1);
    });
  });
}
