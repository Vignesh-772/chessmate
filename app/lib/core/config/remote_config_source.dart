import 'dart:convert';

import 'package:firebase_remote_config/firebase_remote_config.dart';
import 'package:flutter/foundation.dart';

import 'app_config.dart';
import 'config_client.dart';

/// Builds an [AppConfig] out of Firebase Remote Config parameters.
///
/// The same parameter names the server reads — `flag_<feature>` for each
/// switch and a JSON string for each structured value — so one console change
/// means the same thing whichever side happens to read it.
///
/// Worth knowing which side you want. When the SERVER is on Remote Config, the
/// app can keep talking to `/v1/app-config` and gets the same values with one
/// fetch a minute for the whole userbase. Pointing the app at Remote Config
/// directly means one fetch per install per interval instead, which is what
/// Firebase actually charges for. It exists for the case where you want the
/// app to keep working to a fresh config with the server unreachable.
class RemoteConfigSource {
  RemoteConfigSource({FirebaseRemoteConfig? remoteConfig})
      : _config = remoteConfig;

  final FirebaseRemoteConfig? _config;

  /// Config changes as the console publishes them, pushed rather than polled.
  ///
  /// This is the thing a server cannot have. The client SDK holds a connection
  /// open and Google pushes an invalidation the moment somebody publishes, so
  /// a flag reaches every running app in seconds and a closed app picks it up
  /// on its next launch — no polling anywhere, on any side.
  ///
  /// Empty when Remote Config is absent, which is a device with no Play
  /// Services and a perfectly supported state.
  Stream<void> get updates =>
      _config?.onConfigUpdated.map((_) {}) ?? const Stream<void>.empty();

  /// Which source the console says to use, or null if it has no opinion.
  ///
  /// The switch lives in Remote Config rather than beside the config it
  /// selects, and deliberately: it is the one parameter that must be readable
  /// before we know where to read anything else. Put it on the server and
  /// moving traffic off a broken server would need the broken server.
  ///
  /// Read after [fetch], which is what activates the values.
  ConfigSource? sourceOverride() =>
      configSourceFromName(_raw('config_source'));

  String? _raw(String key) {
    final config = _config;
    if (config == null) return null;
    try {
      final value = config.getValue(key);
      if (value.source == ValueSource.valueStatic) return null;
      final text = value.asString();
      return text.isEmpty ? null : text;
    } on Object {
      return null;
    }
  }

  /// Fetches and builds. Null when Remote Config is not available at all,
  /// which the caller treats as "keep what you have".
  Future<AppConfig?> fetch() async {
    final config = _config;
    if (config == null) return null;
    try {
      // The SDK caches on its own and honours minimumFetchInterval, so calling
      // this on every launch does not mean fetching on every launch.
      await config.fetchAndActivate();
      return _build(config);
    } on Object catch (error) {
      debugPrint('remote config: $error');
      return null;
    }
  }

  AppConfig _build(FirebaseRemoteConfig config) {
    String? raw(String key) {
      final value = config.getValue(key);
      // An unset key comes back as a static default rather than nothing, so
      // the source is what says whether the console has an opinion.
      if (value.source == ValueSource.valueStatic) return null;
      final text = value.asString();
      return text.isEmpty ? null : text;
    }

    T? decode<T>(String key) {
      final text = raw(key);
      if (text == null) return null;
      try {
        return jsonDecode(text) as T;
      } on Object catch (error) {
        // One mistyped parameter costs that parameter, not the document.
        debugPrint('remote config: $key is not valid JSON ($error)');
        return null;
      }
    }

    const fallback = AppConfig.fallback;
    return AppConfig(
      configVersion: int.tryParse(raw('config_version') ?? '') ?? 0,
      minSupportedBuild: BuildFloor.fromJson(
        decode<Map<String, dynamic>>('min_supported_build'),
      ),
      latestBuild:
          BuildFloor.fromJson(decode<Map<String, dynamic>>('latest_build')),
      update: UpdatePrompt.fromJson(decode<Map<String, dynamic>>('update')),
      maintenance:
          Maintenance.fromJson(decode<Map<String, dynamic>>('maintenance')),
      flags: {
        // One boolean per feature. Absent means ON, matching the rule
        // everywhere else: a feature the console has never heard of belongs to
        // a newer build.
        for (final name in knownFeatures)
          name: switch (raw('flag_$name')?.trim()) {
            null => true,
            'true' || 'TRUE' || 'True' || '1' => true,
            _ => false,
          },
      },
      timeControls: () {
        final served = decode<List<dynamic>>('time_controls');
        if (served == null || served.isEmpty) return fallback.timeControls;
        return [for (final t in served) t as String];
      }(),
      difficulty: decode<List<dynamic>>('difficulty'),
    );
  }
}
