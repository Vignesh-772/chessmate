import 'dart:convert';
import 'dart:io' show Platform;

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;
import 'package:shared_preferences/shared_preferences.dart';

import 'app_config.dart';
import 'remote_config_source.dart';

/// Fetches and caches the server's config document.
///
/// The single most important property here is that it **fails open**. Config
/// unreachable falls back to the last good copy, and if there is none, to the
/// values compiled into the binary — never to an error screen. That is safe
/// precisely because enforcement lives on the server: a client that carries on
/// with stale config still gets refused by the API if it is genuinely too old.
/// Where the app reads its configuration from.
enum ConfigSource {
  /// `GET /v1/app-config`. The default, and the cheaper one: whatever the
  /// SERVER reads from — its database or Remote Config — reaches every install
  /// through one server-side fetch rather than one per device.
  server,

  /// Firebase Remote Config, read directly on the device. Keeps working to a
  /// fresh config with the server unreachable, at the cost of a fetch per
  /// install per interval, which is what Firebase bills for.
  firebase,
}

class ConfigClient extends ChangeNotifier {
  ConfigClient({
    required this.baseUrl,
    required this.buildNumber,
    http.Client? httpClient,
    TargetPlatformKind? platform,
    this.source = ConfigSource.server,
    this.remote,
  })  : _http = httpClient ?? http.Client(),
        platform = platform ??
            (Platform.isAndroid
                ? TargetPlatformKind.android
                : TargetPlatformKind.ios);

  static const _cacheKey = 'app_config_cache';
  static const _etagKey = 'app_config_etag';

  final String baseUrl;
  final int buildNumber;
  final TargetPlatformKind platform;
  final ConfigSource source;
  final http.Client _http;

  /// Only used when [source] is [ConfigSource.firebase]. Public because a
  /// private field cannot be a named parameter in Dart.
  final RemoteConfigSource? remote;

  AppConfig _config = AppConfig.fallback;
  GateDecision _gate = GateDecision.allowed;
  bool _everFetched = false;

  AppConfig get config => _config;
  GateDecision get gate => _gate;

  /// True once we have heard from the server at least once this run. Until
  /// then the app is running on cached or compiled-in values.
  bool get isFresh => _everFetched;

  /// Loads the cached document so the first frame is not on defaults.
  Future<void> loadCache() async {
    try {
      final prefs = await SharedPreferences.getInstance();
      final raw = prefs.getString(_cacheKey);
      if (raw != null) {
        _config = AppConfig.fromJson(jsonDecode(raw) as Map<String, dynamic>);
        _gate = gateFor(_config, platform, buildNumber);
      }
    } on Object {
      // A corrupt cache is not worth a crash; the fallback is right there.
    }
    notifyListeners();
  }

  /// Fetches the document, honouring the cached ETag.
  ///
  /// Never throws. A failure leaves the previous configuration in place.
  Future<void> refresh() async {
    if (source == ConfigSource.firebase) {
      await _refreshFromRemoteConfig();
      return;
    }
    try {
      final prefs = await SharedPreferences.getInstance();
      final etag = prefs.getString(_etagKey);

      final uri = Uri.parse(
        '$baseUrl/v1/app-config?platform=${platform.name}&build=$buildNumber',
      );
      final response = await _http.get(uri, headers: {
        'if-none-match': ?etag,
      }).timeout(const Duration(seconds: 8));

      switch (response.statusCode) {
        case 200:
          _config = AppConfig.fromJson(
              jsonDecode(response.body) as Map<String, dynamic>);
          _gate = gateFor(_config, platform, buildNumber);
          _everFetched = true;
          await prefs.setString(_cacheKey, jsonEncode(_config.toJson()));
          final newEtag = response.headers['etag'];
          if (newEtag != null) await prefs.setString(_etagKey, newEtag);

        case 304:
          // Nothing changed. The cached document is already loaded.
          _everFetched = true;

        case 426:
          // The server refused us outright. Believe it even if our own copy of
          // the floor says otherwise — the server is the authority.
          _gate = GateDecision.updateRequired;
          _everFetched = true;

        case 503:
          _gate = GateDecision.maintenance;
          _everFetched = true;

        default:
          // Anything else is treated as unreachable: keep what we have.
          break;
      }
    } on Object {
      // Deliberately silent. See the class comment: config is not allowed to
      // be the reason somebody cannot play.
    }
    notifyListeners();
  }

  /// The Remote Config path.
  ///
  /// Cached to disk like the server path, so a cold start with no network
  /// still has the last document rather than the compiled-in one.
  Future<void> _refreshFromRemoteConfig() async {
    try {
      final fetched = await remote?.fetch();
      if (fetched != null) {
        _config = fetched;
        _gate = gateFor(_config, platform, buildNumber);
        _everFetched = true;
        final prefs = await SharedPreferences.getInstance();
        await prefs.setString(_cacheKey, jsonEncode(_config.toJson()));
      }
    } on Object {
      // Same rule: keep what we have.
    }
    notifyListeners();
  }

  /// Whether an optional update prompt should be shown now.
  ///
  /// Capped and snoozed, because a nag that appears every launch is one people
  /// learn to dismiss without reading.
  Future<bool> shouldNagAboutUpdate(DateTime now) async {
    if (_config.update.mode != UpdateMode.optional) return false;
    if (buildNumber >= _config.latestBuild.forPlatform(platform)) return false;

    try {
      final prefs = await SharedPreferences.getInstance();
      final key = 'update_nag_${_config.latestBuild.forPlatform(platform)}';
      final count = prefs.getInt('${key}_count') ?? 0;
      if (count >= _config.update.maxNags) return false;

      final lastMs = prefs.getInt('${key}_at');
      if (lastMs != null) {
        final since = now.difference(DateTime.fromMillisecondsSinceEpoch(lastMs));
        if (since.inHours < _config.update.nagIntervalHours) return false;
      }
      await prefs.setInt('${key}_count', count + 1);
      await prefs.setInt('${key}_at', now.millisecondsSinceEpoch);
      return true;
    } on Object {
      return false;
    }
  }
}
