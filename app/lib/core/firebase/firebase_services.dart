import 'dart:async';

import 'package:firebase_core/firebase_core.dart';
import 'package:firebase_crashlytics/firebase_crashlytics.dart';
import 'package:firebase_messaging/firebase_messaging.dart';
import 'package:firebase_remote_config/firebase_remote_config.dart';
import 'package:flutter/foundation.dart';

import 'firebase_options.dart';

/// Crash reporting, push, and client-side flags — all optional.
///
/// Every one of these is a convenience the app can do without, so the whole
/// integration is written to be absent. With no Firebase project configured
/// (see [DefaultFirebaseOptions]) [start] returns having done nothing, every
/// accessor returns a safe default, and the app is fully playable. That is not
/// a temporary state to be cleaned up later: an offline chess game whose board
/// depends on a analytics SDK having initialised is a badly built chess game.
class FirebaseServices {
  FirebaseServices._();

  static final FirebaseServices instance = FirebaseServices._();

  bool _available = false;
  FirebaseRemoteConfig? _remoteConfig;
  String? _pushToken;

  /// Whether a Firebase project is configured and initialised.
  bool get isAvailable => _available;

  /// The FCM registration token, once push has been granted. Null otherwise.
  String? get pushToken => _pushToken;

  /// The Remote Config handle, for reading the whole configuration document
  /// rather than a single flag. Null when Firebase is not configured.
  FirebaseRemoteConfig? get remoteConfig => _remoteConfig;

  /// Initialises whatever is configured. Never throws.
  ///
  /// Called during startup, so a Firebase outage, a bad config file or a
  /// device with no Play Services must not be able to stop the app opening.
  Future<void> start() async {
    final options = DefaultFirebaseOptions.maybeCurrent;
    if (options == null) return;

    try {
      await Firebase.initializeApp(options: options);
      _available = true;
    } on Object catch (error) {
      debugPrint('Firebase unavailable: $error');
      return;
    }

    await _startCrashlytics();
    await _startRemoteConfig();
    // Push is asked for last: it is the only one that shows the user a system
    // prompt, and asking for notifications before anything has happened is how
    // you get it denied for good.
  }

  Future<void> _startCrashlytics() async {
    try {
      final crashlytics = FirebaseCrashlytics.instance;
      // Off in debug: local stack traces are more useful than a dashboard, and
      // filling the dashboard with a developer's own crashes hides real ones.
      await crashlytics.setCrashlyticsCollectionEnabled(kReleaseMode);

      final flutterOnError = FlutterError.onError;
      FlutterError.onError = (details) {
        flutterOnError?.call(details);
        crashlytics.recordFlutterFatalError(details);
      };
      PlatformDispatcher.instance.onError = (error, stack) {
        crashlytics.recordError(error, stack, fatal: true);
        return true;
      };
    } on Object catch (error) {
      debugPrint('Crashlytics unavailable: $error');
    }
  }

  Future<void> _startRemoteConfig() async {
    try {
      final config = FirebaseRemoteConfig.instance;
      await config.setConfigSettings(
        RemoteConfigSettings(
          fetchTimeout: const Duration(seconds: 10),
          // Frequent enough to be useful for a flag, infrequent enough not to
          // be a request per launch.
          minimumFetchInterval: const Duration(hours: 1),
        ),
      );
      await config.setDefaults(const {
        'tutorial_prompt': true,
        'arenas_enabled': true,
        'rooms_enabled': true,
        // The evaluation bar in online games. A flag rather than a build
        // because a bar that arrives with an app update reaches players at
        // different times, and for a while some would see it and their
        // opponents would not — which is the only way this feature is unfair.
        'eval_bar_enabled': true,
      });
      await config.fetchAndActivate();
      _remoteConfig = config;
    } on Object catch (error) {
      debugPrint('Remote Config unavailable: $error');
    }
  }

  /// A client-side flag.
  ///
  /// Remote Config deliberately does NOT carry the things `/v1/app-config`
  /// carries. The server owns the minimum supported build, maintenance mode
  /// and the difficulty ladder, because those are kill-switches and a
  /// kill-switch with two sources of truth is a kill-switch nobody trusts.
  /// This is for the softer client-only choices — whether to nudge somebody
  /// towards the tutorial, whether a new screen is on — where being an hour
  /// stale costs nothing.
  bool flag(String name, {bool orElse = true}) {
    final config = _remoteConfig;
    if (config == null) return orElse;
    try {
      final value = config.getValue(name);
      // An unset key comes back as a static default rather than nothing, so
      // the source is what says whether Remote Config actually has an opinion.
      if (value.source == ValueSource.valueStatic) return orElse;
      return value.asBool();
    } on Object {
      return orElse;
    }
  }

  String stringFlag(String name, {String orElse = ''}) {
    final config = _remoteConfig;
    if (config == null) return orElse;
    try {
      final value = config.getValue(name);
      if (value.source == ValueSource.valueStatic) return orElse;
      return value.asString();
    } on Object {
      return orElse;
    }
  }

  /// Asks for notification permission and returns the registration token.
  ///
  /// Called when the player does something that implies they want to be told
  /// about it — joining an arena that has not started, or hosting a room —
  /// rather than on first launch. Returns null if Firebase is absent or
  /// permission is refused, and refusal is a final answer, not a prompt to ask
  /// again.
  Future<String?> enablePush() async {
    if (!_available) return null;
    try {
      final messaging = FirebaseMessaging.instance;
      final settings = await messaging.requestPermission();
      if (settings.authorizationStatus == AuthorizationStatus.denied) {
        return null;
      }
      _pushToken = await messaging.getToken();
      return _pushToken;
    } on Object catch (error) {
      debugPrint('Push unavailable: $error');
      return null;
    }
  }

  /// A stream of pushes that arrive while the app is open.
  Stream<RemoteMessage> get foregroundMessages =>
      _available ? FirebaseMessaging.onMessage : const Stream.empty();

  /// Notes something for the next crash report.
  ///
  /// Cheap enough to call freely: with Crashlytics absent this is a no-op.
  void breadcrumb(String message) {
    if (!_available) return;
    try {
      FirebaseCrashlytics.instance.log(message);
    } on Object {
      // Never worth an error.
    }
  }

  /// Ties crashes to an account, so a report can be matched to the games
  /// around it. The public id rather than the UUID: it is the one that appears
  /// in support conversations.
  void identify(String publicId) {
    if (!_available) return;
    try {
      FirebaseCrashlytics.instance.setUserIdentifier(publicId);
    } on Object {
      // Never worth an error.
    }
  }
}
