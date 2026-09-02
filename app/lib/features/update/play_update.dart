import 'dart:async';
import 'dart:io' show Platform;

import 'package:flutter/foundation.dart';
import 'package:in_app_update/in_app_update.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../../core/config/app_config.dart';

/// How hard to push an update.
enum UpdateUrgency {
  /// Leave them alone.
  none,

  /// Download in the background and offer a restart when it is ready. The
  /// player keeps playing throughout.
  flexible,

  /// Play takes over the screen until the update is installed.
  immediate,
}

/// What to do about the version somebody is running.
///
/// A pure function on purpose. This is the one piece of the update story with
/// real branching in it — floors, modes, how often somebody has already been
/// asked — and every branch is a way to nag a player who does not deserve it or
/// to fail to stop one who cannot play. Keeping Play and its platform channels
/// out of here is what makes all of it testable.
///
/// The two halves are deliberately different in kind. The **floor** is
/// enforcement: below it the server will not talk to this build, so there is
/// nothing to negotiate and the update is immediate. The **mode** is a
/// preference we are expressing, so it is subject to the nag budget the config
/// carries alongside it.
UpdateUrgency urgencyFor({
  required AppConfig config,
  required TargetPlatformKind platform,
  required int build,
  required int nagsSoFar,
  required DateTime? lastNagAt,
  required DateTime now,
}) {
  // Below the floor the server refuses this build outright. Nothing here is a
  // matter of taste.
  if (build < config.minSupportedBuild.forPlatform(platform)) {
    return UpdateUrgency.immediate;
  }

  switch (config.update.mode) {
    case UpdateMode.forced:
      return UpdateUrgency.immediate;

    case UpdateMode.none:
      return UpdateUrgency.none;

    case UpdateMode.optional:
      // Nothing newer than what they are already running. `latest_build` is
      // the only thing that knows this without asking Play, and asking Play
      // costs a round trip on every launch.
      if (config.latestBuild.forPlatform(platform) <= build) {
        return UpdateUrgency.none;
      }
      if (nagsSoFar >= config.update.maxNags) return UpdateUrgency.none;
      if (lastNagAt != null &&
          now.difference(lastNagAt) <
              Duration(hours: config.update.nagIntervalHours)) {
        return UpdateUrgency.none;
      }
      return UpdateUrgency.flexible;
  }
}

/// What Play said when asked.
class PlayUpdateState {
  const PlayUpdateState({
    required this.available,
    required this.immediateAllowed,
    required this.flexibleAllowed,
  });

  /// Nothing to offer: not installed from Play, already current, or Play
  /// itself unreachable. All three are the same to us.
  static const nothing = PlayUpdateState(
    available: false,
    immediateAllowed: false,
    flexibleAllowed: false,
  );

  final bool available;
  final bool immediateAllowed;
  final bool flexibleAllowed;
}

/// The Play in-app update flow, behind a seam.
///
/// Play refuses to do any of this unless the app was installed by Play and a
/// newer build is live on a track the account is on — so a debug build, a CI
/// artifact, and every widget test see nothing at all. That is not a case to
/// work around; it is why [UpdateGate]'s own blocking screen stays as the
/// backstop rather than being replaced by this.
abstract interface class PlayUpdates {
  Future<PlayUpdateState> check();

  /// Hands the screen to Play until the update is installed.
  Future<bool> immediate();

  /// Starts a background download. Completion arrives on [downloaded].
  Future<bool> flexible();

  /// Installs a finished flexible download, restarting the app.
  Future<void> complete();

  /// Fires when a flexible download has finished and is waiting to install.
  Stream<void> get downloaded;
}

/// The real thing. Android only; every other platform reports nothing.
class LivePlayUpdates implements PlayUpdates {
  @override
  Future<PlayUpdateState> check() async {
    if (!_onAndroid) return PlayUpdateState.nothing;
    try {
      final info = await InAppUpdate.checkForUpdate();
      return PlayUpdateState(
        available:
            info.updateAvailability == UpdateAvailability.updateAvailable,
        immediateAllowed: info.immediateUpdateAllowed,
        flexibleAllowed: info.flexibleUpdateAllowed,
      );
    } on Object catch (error) {
      // Reached on every build Play did not install, which includes every
      // developer build. Not worth a crash report, and never worth blocking
      // somebody who only wants to play chess.
      debugPrint('in-app update: $error');
      return PlayUpdateState.nothing;
    }
  }

  @override
  Future<bool> immediate() async {
    if (!_onAndroid) return false;
    try {
      final result = await InAppUpdate.performImmediateUpdate();
      return result == AppUpdateResult.success;
    } on Object catch (error) {
      debugPrint('immediate update: $error');
      return false;
    }
  }

  @override
  Future<bool> flexible() async {
    if (!_onAndroid) return false;
    try {
      final result = await InAppUpdate.startFlexibleUpdate();
      return result == AppUpdateResult.success;
    } on Object catch (error) {
      debugPrint('flexible update: $error');
      return false;
    }
  }

  @override
  Future<void> complete() async {
    if (!_onAndroid) return;
    try {
      await InAppUpdate.completeFlexibleUpdate();
    } on Object catch (error) {
      debugPrint('complete update: $error');
    }
  }

  @override
  Stream<void> get downloaded {
    if (!_onAndroid) return const Stream<void>.empty();
    return InAppUpdate.installUpdateListener
        .where((status) => status == InstallStatus.downloaded)
        .map((_) {});
  }

  /// `Platform` throws on web, and this whole feature is a Play feature.
  static bool get _onAndroid {
    if (kIsWeb) return false;
    try {
      return Platform.isAndroid;
    } on Object {
      return false;
    }
  }
}

/// How often somebody has already been asked to update, and when.
///
/// Not in [Settings]: that class is what the player has chosen, and this is
/// bookkeeping about what we have done to them. Mixing the two makes "reset my
/// settings" mean something nobody intended.
///
/// The count is per build. A player who declined three times for build 63 has
/// spent their budget on build 63; build 70 is a new thing to be told about,
/// not a continuation of the same nagging.
class UpdateNags {
  UpdateNags._();

  static final UpdateNags instance = UpdateNags._();

  static const _buildKey = 'update_nag_build';
  static const _countKey = 'update_nag_count';
  static const _atKey = 'update_nag_at';

  int _build = 0;
  int _count = 0;
  DateTime? _at;
  bool _loaded = false;

  /// How many times we have raised this build, and when we last did.
  int countFor(int build) => build == _build ? _count : 0;
  DateTime? lastAtFor(int build) => build == _build ? _at : null;

  Future<void> load() async {
    if (_loaded) return;
    try {
      final prefs = await SharedPreferences.getInstance();
      _build = prefs.getInt(_buildKey) ?? 0;
      _count = prefs.getInt(_countKey) ?? 0;
      final millis = prefs.getInt(_atKey);
      _at = millis == null
          ? null
          : DateTime.fromMillisecondsSinceEpoch(millis);
    } on Object {
      // Unreadable bookkeeping means we may ask once more than we meant to,
      // which is a far better failure than refusing to start.
    }
    _loaded = true;
  }

  Future<void> record(int build, DateTime at) async {
    await load();
    _count = build == _build ? _count + 1 : 1;
    _build = build;
    _at = at;
    try {
      final prefs = await SharedPreferences.getInstance();
      await prefs.setInt(_buildKey, _build);
      await prefs.setInt(_countKey, _count);
      await prefs.setInt(_atKey, at.millisecondsSinceEpoch);
    } on Object {
      // As above.
    }
  }

  /// For tests.
  void resetForTesting() {
    _build = 0;
    _count = 0;
    _at = null;
    _loaded = false;
  }
}
