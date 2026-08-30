/// Every feature that can be switched off from the server, by name.
///
/// The same list as `crates/server/src/config.rs`. Constants rather than string
/// literals at the call sites, because a flag that silently does nothing when
/// somebody types `tournament` instead of `tournaments` reports success and
/// changes nothing, which is worse than having no switch at all.
///
/// Turning one off here only hides the UI. The server refuses the feature's own
/// endpoints as well — a flag the client can ignore is not a kill switch.
abstract final class Feature {
  static const online = 'online';
  static const rooms = 'rooms';
  static const tournaments = 'tournaments';
  static const leaderboard = 'leaderboard';
  static const voice = 'voice';
  static const ratings = 'ratings';
  static const gameSync = 'game_sync';
  static const push = 'push';
  static const puzzles = 'puzzles';
  static const tutorial = 'tutorial';
  static const analysis = 'analysis';
  static const hotSeat = 'hot_seat';
  static const offline = 'offline';

  /// The evaluation bar beside the board.
  ///
  /// Here rather than in Remote Config on the device, where it started. The
  /// bar is a kill switch — the reason it is a flag at all is that a build
  /// reaches players at different times, leaving one side of a game with it
  /// and the other without — and a kill switch read from a different source
  /// than every other kill switch is one nobody can reason about.
  static const evalBar = 'eval_bar';
}

/// Every feature name, so a source that has to enumerate them can.
///
/// Kept beside the constants rather than derived, because Dart has no
/// reflection over a class of statics and a list that can drift from the
/// constants is exactly the bug the constants exist to prevent — so a test
/// checks this against the server's list.
const knownFeatures = <String>[
  Feature.online,
  Feature.rooms,
  Feature.tournaments,
  Feature.leaderboard,
  Feature.voice,
  Feature.ratings,
  Feature.gameSync,
  Feature.push,
  Feature.puzzles,
  Feature.tutorial,
  Feature.analysis,
  Feature.hotSeat,
  Feature.offline,
  Feature.evalBar,
];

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
    this.difficulty,
  });

  final int configVersion;
  final BuildFloor minSupportedBuild;
  final BuildFloor latestBuild;
  final UpdatePrompt update;
  final Maintenance maintenance;
  final Map<String, bool> flags;
  final List<String> timeControls;

  /// The difficulty ladder, served so it can be rebalanced from telemetry
  /// without shipping a release. Null means "use what shipped in the binary" —
  /// which is also what a config outage gives you, and is why the compiled-in
  /// ladder is a real fallback rather than dead code.
  final List<dynamic>? difficulty;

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
        difficulty: json['difficulty'] as List<dynamic>?,
      );

  Map<String, dynamic> toJson() => {
        'config_version': configVersion,
        'min_supported_build': minSupportedBuild.toJson(),
        'latest_build': latestBuild.toJson(),
        'update': update.toJson(),
        'maintenance': maintenance.toJson(),
        'flags': flags,
        'time_controls': timeControls,
        'difficulty': difficulty,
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
