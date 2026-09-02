import 'dart:async';

import 'package:flutter/material.dart';

import 'core/config/config_client.dart';
import 'core/config/remote_config_source.dart';
import 'core/firebase/firebase_services.dart';
import 'core/settings.dart';
import 'features/puzzles/puzzle.dart';
import 'features/update/play_update.dart';
import 'features/update/update_gate.dart';
import 'core/theme.dart';
import 'features/home/home_page.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  // Read preferences before the first frame so the board never flashes the
  // default palette on the way to the chosen one.
  await Settings.instance.load();

  // The board paints pieces on its very first frame. An image-backed set
  // resolves through the asset bundle, so decoding them there would show an
  // empty grid for a frame or two; a set drawn from paths makes this a no-op.
  try {
    await Settings.instance.pieceSet.precache();
  } catch (_) {
    // Art that will not decode is not a reason to refuse to start.
  }
  await PuzzleStore.instance.loadSaved();

  // Crash reporting and flags, if a Firebase project is configured. With none
  // this returns having done nothing, which is a supported state: an offline
  // chess game whose board depends on an analytics SDK having initialised is a
  // badly built chess game.
  await FirebaseServices.instance.start();

  // Read the cached config before the first frame, then refresh in the
  // background. The app must never wait on the network to start: config is a
  // steering wheel, not an ignition key.
  // Only the fallback. The console decides at runtime — `config_source` in
  // Remote Config — so the source can be moved without a release, including
  // moving off a server that is having a bad day. This is what happens when
  // there is no console to ask: a device with no Play Services.
  const sourceName = String.fromEnvironment(
    'CHESSMATE_CONFIG_SOURCE',
    defaultValue: 'server',
  );
  final source = sourceName == 'firebase'
      ? ConfigSource.firebase
      : ConfigSource.server;

  final config = ConfigClient(
    baseUrl: const String.fromEnvironment(
      'CHESSMATE_API',
      defaultValue: 'http://localhost:8080',
    ),
    buildNumber: const int.fromEnvironment('CHESSMATE_BUILD', defaultValue: 1),
    source: source,
    // Always supplied, whatever the fallback says. The switch that chooses
    // the source lives in Remote Config, so it has to be readable before the
    // choice is made — and the realtime subscription hangs off the same
    // object.
    remote: RemoteConfigSource(
      remoteConfig: FirebaseServices.instance.remoteConfig,
    ),
  );
  await config.loadCache();
  unawaited(config.refresh());

  runApp(ChessMateApp(config: config));
}

class ChessMateApp extends StatelessWidget {
  const ChessMateApp({super.key, required this.config});

  final ConfigClient config;

  /// One for the life of the app.
  ///
  /// Built here rather than in `build`: this widget rebuilds on every settings
  /// change, and handing `UpdateGate` a different object each time is the kind
  /// of thing that works until the day it holds state.
  static final _playUpdates = LivePlayUpdates();

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: Settings.instance,
      builder: (context, _) => MaterialApp(
        title: 'ChessMate',
        debugShowCheckedModeBanner: false,
        theme: chessmateTheme(Brightness.light),
        darkTheme: chessmateTheme(Brightness.dark),
        home: UpdateGate(
          config: config,
          // Play's own update flow. Which of immediate and flexible it runs
          // is decided by the same config document that decides whether the
          // gate's blocking screen appears — see `urgencyFor`.
          playUpdates: _playUpdates,
          child: HomePage(config: config),
        ),
      ),
    );
  }
}
