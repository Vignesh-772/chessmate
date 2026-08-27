import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:livekit_client/livekit_client.dart' as lk;

import 'voice_controller.dart';

/// The audio half of voice chat, over LiveKit.
///
/// This is the only part of voice that needs a real LiveKit project; everything
/// above [VoiceTransport] is exercised by `voice_test.dart` with no microphone
/// and no network. Keeping the seam here is what let the whole feature —
/// tokens, age rules, the push-to-talk button, blocking and reporting — be
/// built and tested before there was a project to point it at.
class LiveKitTransport implements VoiceTransport {
  LiveKitTransport();

  lk.Room? _room;
  lk.EventsListener<lk.RoomEvent>? _events;

  /// Who is muted locally, applied to anybody who joins later as well.
  ///
  /// Held here rather than read back off the room because a participant can
  /// reconnect mid-game, and a mute that quietly lapses when somebody's train
  /// goes into a tunnel is worse than no mute at all.
  bool _opponentMuted = false;

  @override
  Future<void> connect(VoiceGrant grant) async {
    await disconnect();

    final room = lk.Room(
      roomOptions: const lk.RoomOptions(
        // Audio only, and deliberately: the grant the server mints permits the
        // microphone and nothing else, so asking for a camera here would just
        // be refused at the far end.
        adaptiveStream: false,
        dynacast: true,
      ),
    );

    _events = room.createListener()
      ..on<lk.ParticipantConnectedEvent>((event) {
        // A local mute has to survive the other player reconnecting.
        unawaited(_applyMute(event.participant));
      })
      ..on<lk.TrackSubscribedEvent>((event) {
        // And has to be applied to a track that arrives after the mute was
        // set, which is the ordinary case: audio is published a moment after
        // the participant appears.
        unawaited(_applyMute(event.participant));
      });

    await room.connect(
      grant.url,
      grant.token,
      connectOptions: const lk.ConnectOptions(autoSubscribe: true),
    );
    _room = room;

    // Always joined muted, whatever the grant permits. The server's
    // `startsEnabled` says whether this account MAY transmit; it is not a
    // request to start. Muting here as well as in the controller means no path
    // can open somebody's microphone without them asking.
    await room.localParticipant?.setMicrophoneEnabled(false);
  }

  @override
  Future<void> setMicrophoneEnabled(bool enabled) async {
    try {
      await _room?.localParticipant?.setMicrophoneEnabled(enabled);
    } on Object catch (error) {
      // A microphone that will not start is worth knowing about, but it must
      // never take the game down with it.
      debugPrint('microphone: $error');
    }
  }

  @override
  Future<void> setOpponentMuted(bool muted) async {
    _opponentMuted = muted;
    final room = _room;
    if (room == null) return;
    for (final participant in room.remoteParticipants.values) {
      await _applyMute(participant);
    }
  }

  Future<void> _applyMute(lk.Participant participant) async {
    if (participant is! lk.RemoteParticipant) return;
    try {
      for (final publication in participant.audioTrackPublications) {
        if (_opponentMuted) {
          await publication.disable();
        } else {
          await publication.enable();
        }
      }
    } on Object catch (error) {
      debugPrint('mute: $error');
    }
  }

  @override
  Future<void> disconnect() async {
    await _events?.dispose();
    _events = null;
    final room = _room;
    _room = null;
    if (room == null) return;
    try {
      await room.disconnect();
      await room.dispose();
    } on Object catch (error) {
      debugPrint('voice disconnect: $error');
    }
  }
}
