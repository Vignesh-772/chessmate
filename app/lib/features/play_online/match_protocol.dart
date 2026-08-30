import 'package:dartchess/dartchess.dart';

/// Messages the server sends. Mirrors `crates/server/src/ws.rs`.
sealed class ServerEvent {
  const ServerEvent();

  /// Returns null for anything we do not recognise.
  ///
  /// Unknown messages are ignored rather than fatal: the server may be newer
  /// than this build, and a client that disconnects on an unfamiliar message
  /// turns every deploy into an outage.
  static ServerEvent? parse(Map<String, dynamic> json) {
    return switch (json['t']) {
      'match_found' => MatchFound(
          gameId: json['game_id'] as String,
          yourColour: json['your_colour'] == 'white' ? Side.white : Side.black,
          opponent: json['opponent'] as String,
          you: PlayerProfile.fromJson(json['you'] as Map<String, dynamic>?),
          opponentProfile: PlayerProfile.fromJson(
            json['opponent_profile'] as Map<String, dynamic>?,
          ),
          timeControl: json['time_control'] as String,
          whiteMs: json['white_ms'] as int,
          blackMs: json['black_ms'] as int,
          tournament: json['tournament'] as String?,
        ),
      'move_applied' => MoveApplied(
          gameId: json['game_id'] as String,
          uci: json['uci'] as String,
          san: json['san'] as String,
          fen: json['fen'] as String,
          whiteMs: json['white_ms'] as int,
          blackMs: json['black_ms'] as int,
        ),
      'move_rejected' => MoveRejected(
          gameId: json['game_id'] as String,
          seq: json['seq'] as int,
          reason: json['reason'] as String,
        ),
      'game_over' => GameOver(
          gameId: json['game_id'] as String,
          result: json['result'] as String,
          reason: json['reason'] as String,
        ),
      'state_resume' => StateResume(
          gameId: json['game_id'] as String,
          fen: json['fen'] as String,
          history: [
            for (final m in json['history'] as List<dynamic>) m as String,
          ],
          whiteMs: json['white_ms'] as int,
          blackMs: json['black_ms'] as int,
          yourColour: json['your_colour'] == 'white' ? Side.white : Side.black,
          opponent: json['opponent'] as String?,
          you: PlayerProfile.fromJson(json['you'] as Map<String, dynamic>?),
          opponentProfile: PlayerProfile.fromJson(
            json['opponent_profile'] as Map<String, dynamic>?,
          ),
        ),
      'opponent_disconnected' => OpponentDisconnected(
          gameId: json['game_id'] as String,
          graceSeconds: json['grace_seconds'] as int,
        ),
      'opponent_reconnected' =>
        OpponentReconnected(gameId: json['game_id'] as String),
      'rating_update' => RatingUpdate(
          gameId: json['game_id'] as String,
          speed: json['speed'] as String? ?? 'blitz',
          rating: json['rating'] as int,
          delta: json['delta'] as int,
          provisional: json['provisional'] as bool? ?? false,
        ),
      'offer_bot_game' => const OfferBotGame(),
      'pong' => const Pong(),
      _ => null,
    };
  }
}

/// One player, as the game screen shows them.
///
/// Arrives with [MatchFound] and again with [StateResume]: a client resumed
/// after being killed never saw the match being made, and would otherwise put
/// two anonymous clocks either side of the board.
class PlayerProfile {
  const PlayerProfile({
    required this.name,
    required this.rating,
    required this.provisional,
  });

  /// What the server sends when it could not read a player.
  ///
  /// Nobody should be unable to play because a display name did not load, so
  /// the screen renders this rather than nothing.
  static const unknown =
      PlayerProfile(name: 'Player', rating: 1500, provisional: true);

  factory PlayerProfile.fromJson(Map<String, dynamic>? json) {
    if (json == null) return unknown;
    return PlayerProfile(
      name: json['name'] as String? ?? unknown.name,
      rating: json['rating'] as int? ?? unknown.rating,
      provisional: json['provisional'] as bool? ?? true,
    );
  }

  final String name;
  final int rating;

  /// A rating with too few games behind it. Shown with a `?` so the number
  /// does not imply a precision it has not earned.
  final bool provisional;

  /// The rating alone. Same `?` convention as the profile screen.
  String get ratingLabel => provisional ? '$rating?' : '$rating';
}

class MatchFound extends ServerEvent {
  const MatchFound({
    required this.gameId,
    required this.yourColour,
    required this.opponent,
    required this.you,
    required this.opponentProfile,
    required this.timeControl,
    required this.whiteMs,
    required this.blackMs,
    this.tournament,
  });
  final String gameId;
  final Side yourColour;

  /// The opponent's id, which is what blocking and reporting act on. A display
  /// name cannot stand in for it.
  final String opponent;
  final PlayerProfile you;
  final PlayerProfile opponentProfile;
  final String timeControl;
  final int whiteMs;
  final int blackMs;

  /// Set when this game is an arena pairing, so the client knows to send the
  /// player back to that arena's lobby afterwards rather than to wherever they
  /// happened to start from.
  final String? tournament;

  bool get isArenaGame => tournament != null;
}

/// What your rating did, sent once the finished game has been written.
///
/// Separate from [GameOver] because the result is known immediately and the
/// rating is not: it arrives a moment later, and may not arrive at all if the
/// game was unrated or the write failed. The screen must show the result
/// either way.
class RatingUpdate extends ServerEvent {
  const RatingUpdate({
    required this.gameId,
    required this.speed,
    required this.rating,
    required this.delta,
    required this.provisional,
  });
  final String gameId;
  final String speed;
  final int rating;
  final int delta;
  final bool provisional;

  String get label {
    final sign = delta > 0 ? '+' : '';
    return '$rating${provisional ? '?' : ''} ($sign$delta)';
  }
}

class MoveApplied extends ServerEvent {
  const MoveApplied({
    required this.gameId,
    required this.uci,
    required this.san,
    required this.fen,
    required this.whiteMs,
    required this.blackMs,
  });
  final String gameId;
  final String uci;
  final String san;
  final String fen;
  final int whiteMs;
  final int blackMs;
}

class MoveRejected extends ServerEvent {
  const MoveRejected({
    required this.gameId,
    required this.seq,
    required this.reason,
  });
  final String gameId;
  final int seq;
  final String reason;
}

class GameOver extends ServerEvent {
  const GameOver({
    required this.gameId,
    required this.result,
    required this.reason,
  });
  final String gameId;
  final String result;
  final String reason;

  /// "win" | "loss" | "draw", from this player's point of view.
  String outcomeFor(Side you) {
    if (result == 'draw') return 'draw';
    final youWon = (result == 'white_wins' && you == Side.white) ||
        (result == 'black_wins' && you == Side.black);
    return youWon ? 'win' : 'loss';
  }

  /// A sentence a player would actually say.
  String describe(Side you) {
    final youWon = (result == 'white_wins' && you == Side.white) ||
        (result == 'black_wins' && you == Side.black);
    final drawn = result == 'draw';
    final how = switch (reason) {
      'checkmate' => 'by checkmate',
      'resignation' => 'by resignation',
      'timeout' => 'on time',
      'stalemate' => 'by stalemate',
      'insufficient_material' => 'for want of material',
      'agreement' => 'by agreement',
      'abandoned' => 'by abandonment',
      'seventy_five_move_rule' => 'by the seventy-five-move rule',
      'fivefold_repetition' => 'by repetition',
      _ => '',
    };
    if (drawn) return 'Draw $how'.trim();
    return youWon ? 'You won $how'.trim() : 'You lost $how'.trim();
  }
}

class StateResume extends ServerEvent {
  const StateResume({
    required this.gameId,
    required this.fen,
    required this.history,
    required this.whiteMs,
    required this.blackMs,
    required this.yourColour,
    required this.you,
    required this.opponentProfile,
    this.opponent,
  });
  final String gameId;
  final String fen;
  final List<String> history;
  final int whiteMs;
  final int blackMs;
  final Side yourColour;

  /// Null only against a server too old to send it; the screen keeps whatever
  /// it already had in that case.
  final String? opponent;
  final PlayerProfile you;
  final PlayerProfile opponentProfile;
}

class OpponentDisconnected extends ServerEvent {
  const OpponentDisconnected({required this.gameId, required this.graceSeconds});
  final String gameId;
  final int graceSeconds;
}

class OpponentReconnected extends ServerEvent {
  const OpponentReconnected({required this.gameId});
  final String gameId;
}

class OfferBotGame extends ServerEvent {
  const OfferBotGame();
}

class Pong extends ServerEvent {
  const Pong();
}

/// Messages the client sends.
abstract final class ClientMessage {
  static Map<String, dynamic> queueJoin(String timeControl) =>
      {'t': 'queue_join', 'time_control': timeControl};

  static Map<String, dynamic> queueLeave() => {'t': 'queue_leave'};

  static Map<String, dynamic> move(String gameId, String uci, int seq) =>
      {'t': 'move_make', 'game_id': gameId, 'uci': uci, 'seq': seq};

  static Map<String, dynamic> resign(String gameId) =>
      {'t': 'resign', 'game_id': gameId};

  static Map<String, dynamic> stateRequest() => {'t': 'state_request'};

  static Map<String, dynamic> ping() => {'t': 'ping'};
}

/// Application close codes the server uses. A generic close cannot tell
/// "update me" from "sign in again" from "the network died".
abstract final class CloseCode {
  static const protocolTooOld = 4001;
  static const authExpired = 4002;
  static const accountRestricted = 4003;
  static const attestationFailed = 4004;

  static String describe(int? code) => switch (code) {
        protocolTooOld => 'This version can no longer play online.',
        authExpired => 'Your session expired. Sign in again.',
        accountRestricted => 'This account is restricted.',
        attestationFailed => 'Rated play needs the official app.',
        _ => 'Connection lost.',
      };
}
