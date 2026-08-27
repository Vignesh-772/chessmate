import 'package:firebase_analytics/firebase_analytics.dart';
import 'package:firebase_crashlytics/firebase_crashlytics.dart';
import 'package:flutter/foundation.dart';

import 'firebase_services.dart';

/// What we record about how the app is used, and what a crash report carries.
///
/// Every method is a no-op when Firebase is not configured, so call sites need
/// no guards and the app stays fully playable without a project.
///
/// **What is deliberately not here.** No move, position, game result or
/// opponent identity is logged. Analytics answers "is anybody using the
/// tutorial", not "what did this person play" — the second is a game history,
/// we already keep one properly, and shipping it to a third party as a side
/// effect of counting screen views is not a trade worth making. The one
/// identifier attached is the public id, which is the one that appears in
/// support conversations anyway.
abstract final class Telemetry {
  /// Event names, as constants.
  ///
  /// Firebase silently accepts any string and then gives you two charts when
  /// somebody types `game_finish` once, so the names live in one place.
  static const gameStarted = 'game_started';
  static const gameFinished = 'game_finished';
  static const roomCreated = 'room_created';
  static const roomJoined = 'room_joined';
  static const arenaJoined = 'arena_joined';
  static const lessonCompleted = 'lesson_completed';
  static const puzzleSolved = 'puzzle_solved';
  static const voiceEnabled = 'voice_enabled';
  static const emailLinked = 'email_linked';
  static const feedbackGiven = 'feedback_given';
  static const gameShared = 'game_shared';

  static FirebaseAnalytics? get _analytics =>
      FirebaseServices.instance.isAvailable ? FirebaseAnalytics.instance : null;

  static Future<void> log(String name, [Map<String, Object>? parameters]) async {
    try {
      await _analytics?.logEvent(name: name, parameters: parameters);
    } on Object catch (error) {
      // Telemetry must never be the reason something did not work.
      debugPrint('telemetry $name: $error');
    }
  }

  static Future<void> screen(String name) async {
    try {
      await _analytics?.logScreenView(screenName: name);
    } on Object catch (error) {
      debugPrint('telemetry screen $name: $error');
    }
    // Also a crash key: knowing which screen somebody was on is most of
    // reading a stack trace that ends inside the framework.
    key('screen', name);
  }

  /// Ties reports to an account, and sets the keys a crash is read with.
  ///
  /// The public id rather than the UUID: it is the one somebody can read out
  /// in a support conversation, which is the whole point of having it.
  static void identify({required String publicId, required bool linked}) {
    FirebaseServices.instance.identify(publicId);
    key('player_id', publicId);
    key('account_linked', linked);
    try {
      _analytics?.setUserId(id: publicId);
    } on Object {
      // Never worth an error.
    }
  }

  /// A custom key on the next crash report.
  ///
  /// Cheap enough to call freely, and worth calling: a crash with no idea what
  /// the player was doing is a stack trace, where one with the screen, the
  /// game kind and the level is usually a reproduction.
  static void key(String name, Object value) {
    if (!FirebaseServices.instance.isAvailable) return;
    try {
      FirebaseCrashlytics.instance.setCustomKey(name, value);
    } on Object {
      // Never worth an error.
    }
  }

  /// Records the start of a game, and pins what it was to any later crash.
  static Future<void> startedGame({
    required String kind,
    int? level,
    String? timeControl,
    bool? hasClock,
  }) async {
    key('game_kind', kind);
    if (level != null) key('level', level);
    if (timeControl != null) key('time_control', timeControl);
    await log(gameStarted, {
      'kind': kind,
      'level': ?level,
      'time_control': ?timeControl,
      'has_clock': ?hasClock?.toString(),
    });
  }

  static Future<void> finishedGame({
    required String kind,
    required String outcome,
    required String termination,
    required int plyCount,
    int? level,
  }) async {
    key('game_kind', 'none');
    await log(gameFinished, {
      'kind': kind,
      'outcome': outcome,
      'termination': termination,
      // Bucketed rather than exact: the question is whether games are short or
      // long, and an exact ply count is a fingerprint of a specific game.
      'length': switch (plyCount) {
        < 20 => 'very_short',
        < 60 => 'short',
        < 120 => 'medium',
        _ => 'long',
      },
      'level': ?level,
    });
  }
}
