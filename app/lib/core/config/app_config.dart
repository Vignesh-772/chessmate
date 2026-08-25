/// The document served by `GET /v1/app-config`.
///
/// Mirrors `crates/server/src/config.rs`. Hand-written rather than generated
/// because it is small and changes rarely; `config_test.dart` pins the encoding
/// against a captured server response so a drift shows up as a failing test
/// rather than a silently-ignored field.
class AppConfig {
  const AppConfig({
    required this.configVersion,
    required this.minSupportedBuild,
    required this.latestBuild,
    required this.update,
    required this.maintenance,
    required this.flags,
    required this.timeControls,
  });

  final int configVersion;
  final BuildFloor minSupportedBuild;
  final BuildFloor latestBuild;
  final UpdatePrompt update;
  final Maintenance maintenance;
  final Map<String, bool> flags;
  final List<String> timeControls;

  /// What ships in the binary.
  ///
  /// Used when config has never been fetched and nothing is cached. The floors
  /// are zero so a config outage can never lock anybody out of their own app.
  static const fallback = AppConfig(
    configVersion: 0,
    minSupportedBuild: BuildFloor(android: 0, ios: 0),
    latestBuild: BuildFloor(android: 0, ios: 0),
    update: UpdatePrompt(
      mode: UpdateMode.none,
      title: '',
      body: '',
      nagIntervalHours: 72,
      maxNags: 3,
    ),
    maintenance: Maintenance(active: false),
    flags: {},
    timeControls: ['1+0', '3+2', '5+0', '10+0', '15+10'],
  );

  /// Unknown flags are ON.
  ///
  /// A client asking about a feature the server has never heard of is a *newer*
  /// client. Defaulting off would break the newest release every time config
  /// lagged a deploy.
  bool flag(String name) => flags[name] ?? true;

  factory AppConfig.fromJson(Map<String, dynamic> json) => AppConfig(
        configVersion: json['config_version'] as int? ?? 0,
        minSupportedBuild:
            BuildFloor.fromJson(json['min_supported_build'] as Map<String, dynamic>?),
        latestBuild: BuildFloor.fromJson(json['latest_build'] as Map<String, dynamic>?),
        update: UpdatePrompt.fromJson(json['update'] as Map<String, dynamic>?),
        maintenance: Maintenance.fromJson(json['maintenance'] as Map<String, dynamic>?),
        flags: {
          for (final entry in (json['flags'] as Map<String, dynamic>? ?? {}).entries)
            entry.key: entry.value == true,
        },
        timeControls: [
          for (final t in (json['time_controls'] as List<dynamic>? ?? const []))
            t as String,
        ],
      );

  Map<String, dynamic> toJson() => {
        'config_version': configVersion,
        'min_supported_build': minSupportedBuild.toJson(),
        'latest_build': latestBuild.toJson(),
        'update': update.toJson(),
        'maintenance': maintenance.toJson(),
        'flags': flags,
        'time_controls': timeControls,
      };
}

/// Per-platform build numbers. Monotonic integers, never version strings —
/// comparing `"1.10.0"` against `"1.9.0"` lexically is a classic outage.
class BuildFloor {
  const BuildFloor({required this.android, required this.ios});

  final int android;
  final int ios;

  int forPlatform(TargetPlatformKind platform) =>
      platform == TargetPlatformKind.android ? android : ios;

  factory BuildFloor.fromJson(Map<String, dynamic>? json) => BuildFloor(
        android: json?['android'] as int? ?? 0,
        ios: json?['ios'] as int? ?? 0,
      );

  Map<String, dynamic> toJson() => {'android': android, 'ios': ios};
}

enum TargetPlatformKind { android, ios }

enum UpdateMode { none, optional, forced }

class UpdatePrompt {
  const UpdatePrompt({
    required this.mode,
    required this.title,
    required this.body,
    required this.nagIntervalHours,
    required this.maxNags,
  });

  final UpdateMode mode;
  final String title;
  final String body;
  final int nagIntervalHours;
  final int maxNags;

  factory UpdatePrompt.fromJson(Map<String, dynamic>? json) => UpdatePrompt(
        mode: switch (json?['mode']) {
          'forced' => UpdateMode.forced,
          'optional' => UpdateMode.optional,
          _ => UpdateMode.none,
        },
        title: json?['title'] as String? ?? '',
        body: json?['body'] as String? ?? '',
        nagIntervalHours: json?['nag_interval_hours'] as int? ?? 72,
        maxNags: json?['max_nags'] as int? ?? 3,
      );

  Map<String, dynamic> toJson() => {
        'mode': mode.name,
        'title': title,
        'body': body,
        'nag_interval_hours': nagIntervalHours,
        'max_nags': maxNags,
      };
}

class Maintenance {
  const Maintenance({required this.active, this.message, this.eta});

  final bool active;
  final String? message;
  final String? eta;

  factory Maintenance.fromJson(Map<String, dynamic>? json) => Maintenance(
        active: json?['active'] == true,
        message: json?['message'] as String?,
        eta: json?['eta'] as String?,
      );

  Map<String, dynamic> toJson() => {
        'active': active,
        if (message != null) 'message': message,
        if (eta != null) 'eta': eta,
      };
}

/// What the app should do about this build.
enum GateDecision {
  /// Carry on.
  allowed,

  /// Below the floor: block online play, keep offline working.
  updateRequired,

  /// Deliberately down.
  maintenance,
}

GateDecision gateFor(
  AppConfig config,
  TargetPlatformKind platform,
  int build,
) {
  if (build < config.minSupportedBuild.forPlatform(platform)) {
    return GateDecision.updateRequired;
  }
  if (config.maintenance.active) return GateDecision.maintenance;
  return GateDecision.allowed;
}
