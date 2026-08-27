import 'package:package_info_plus/package_info_plus.dart';

/// What this build is, read from the build itself.
///
/// From the platform rather than a constant in Dart, so it cannot disagree with
/// what the store and the crash reports say. A hard-coded string here is the
/// version somebody forgot to bump.
class AppVersion {
  const AppVersion({
    required this.name,
    required this.build,
    required this.packageName,
    required this.apiBaseUrl,
  });

  /// `1.0.0` — what a person is told.
  final String name;

  /// `34` — what the stores order releases by, and what a bug report needs.
  final String build;
  final String packageName;

  /// Which server this build talks to. Worth showing: the commonest confusing
  /// bug report is somebody on a build pointed somewhere else.
  final String apiBaseUrl;

  /// `1.0.0 (34)`.
  String get full => '$name ($build)';

  static const _api = String.fromEnvironment(
    'CHESSMATE_API',
    defaultValue: 'http://localhost:8080',
  );

  static AppVersion? _cached;

  /// Reads it once. Never throws: a build that cannot report its own version
  /// is still a build somebody is playing on.
  static Future<AppVersion> load() async {
    if (_cached case final cached?) return cached;
    try {
      final info = await PackageInfo.fromPlatform();
      return _cached = AppVersion(
        name: info.version,
        build: info.buildNumber,
        packageName: info.packageName,
        apiBaseUrl: _api,
      );
    } on Object {
      return _cached = const AppVersion(
        name: 'unknown',
        build: '0',
        packageName: 'in.vickapp.chessmate',
        apiBaseUrl: _api,
      );
    }
  }
}
