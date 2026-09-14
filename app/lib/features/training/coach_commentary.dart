import 'package:dartchess/dartchess.dart';

import '../../core/chess/moves.dart';
import '../analysis/game_analyser.dart';
import '../analysis/move_quality.dart';

/// The coach's explanation of one graded move, in sentences, in two parts.
///
/// [summarize] is what the player sees at once: how much the move cost, and
/// whether it allowed a mate. It never names the better move. [explain] is
/// what they get on asking — the better move, why, and what was missed. The
/// split is deliberate: a coach that volunteers the answer after every move
/// is read as a running commentary to be copied, and the player stops
/// thinking about their own move. Having to ask is what makes it a lesson.
///
/// The review screen shows a glyph and a number and lets you work out the
/// rest; that is fine when you are studying. Mid-game, "a3?! Inaccuracy ·
/// Nf3" was read as an instruction, and the number meant nothing. So the
/// coach says what it means: which move it is talking about, how much it
/// cost in the only currency a player feels — winning chances — and what
/// the better move actually *does*, in words a club player would use.
///
/// The reasons are pattern-matched from the board, not invented. A capture
/// is named by what it takes; a check, a castle, a promotion, a central pawn
/// push and a developing move are each recognised. Anything else gets no
/// reason rather than a made-up one: "Nf3 was stronger" with no explanation
/// is honest, and a wrong explanation is worse than none.
String summarize(MoveAssessment a) {
  if (a.quality == MoveQuality.best) return _bestWords(a);
  final parts = <String>[];
  // What the move hands the opponent is theirs to know at once; only what
  // *should* have been played is withheld.
  final note = a.note;
  if (note != null && note.startsWith('Allows mate')) parts.add(note);
  if (note != null && note.startsWith('Leaves')) parts.add(note);
  parts.add(_chances(a));
  return parts.join(' ');
}

String _bestWords(MoveAssessment a) => a.mateInForWhite == 0
    ? 'Checkmate. Nothing to add.'
    : 'That was the strongest move on the board.';

/// Everything, including the better move and why. See [summarize].
String explain(MoveAssessment a, {required Position before}) {
  if (a.quality == MoveQuality.best) return _bestWords(a);
  final parts = <String>[];

  final best = a.bestMove;
  final bestSan = a.bestSan;

  // Missed or allowed mates are the whole story; say them first.
  final note = a.note;
  if (note != null && note.startsWith('Missed mate')) {
    parts.add(note);
  } else if (note != null && note.startsWith('Allows mate')) {
    parts.add(note);
  }

  if (best != null && bestSan != null) {
    final how = switch (a.quality) {
      MoveQuality.excellent => 'was marginally stronger',
      MoveQuality.good => 'was a little stronger',
      _ => 'was stronger',
    };
    final reason = whyPlay(before, best);
    parts.add(reason == null ? '$bestSan $how.' : '$bestSan $how: $reason.');
  }

  // What the move hands the opponent, where the analyser found something
  // concrete. Its other notes just repeat the sentence above.
  if (note != null && note.startsWith('Leaves')) parts.add(note);

  parts.add(_chances(a));
  return parts.join(' ');
}

/// What [move] does in [position], as a clause: "takes the knight on e5",
/// "gives check", "develops the bishop". Null when nothing recognisable
/// happens — better silent than wrong.
String? whyPlay(Position position, NormalMove move) {
  final role = position.board.roleAt(move.from);
  if (role == null) return null;

  if (isCapture(position, move)) {
    final victim = position.board.roleAt(move.to) ?? Role.pawn;
    return 'it takes the ${victim.name} on ${move.to.name}';
  }

  if (!position.isLegal(move)) return null;
  final next = position.play(move);
  if (next.isCheckmate) return 'it is checkmate';

  if (role == Role.king && (move.from.file - move.to.file).abs() >= 2) {
    return 'it castles and tucks the king away';
  }
  if (move.promotion != null) return 'it promotes the pawn';
  if (next.isCheck) return 'it gives check';

  const centre = {Square.d4, Square.e4, Square.d5, Square.e5};
  if (role == Role.pawn && centre.contains(move.to)) {
    return 'it stakes a claim in the centre';
  }

  final homeRank = position.turn == Side.white ? Rank.first : Rank.eighth;
  if ((role == Role.knight || role == Role.bishop) &&
      move.from.rank == homeRank &&
      move.to.rank != homeRank) {
    return 'it develops the ${role.name}';
  }

  if (role == Role.rook &&
      move.from.rank == homeRank &&
      move.to.rank == homeRank &&
      _onOpenFile(next, move.to)) {
    return 'it puts the rook on an open file';
  }

  return null;
}

bool _onOpenFile(Position position, Square square) {
  for (final sq in Square.values) {
    if (sq.file == square.file && position.board.roleAt(sq) == Role.pawn) {
      return false;
    }
  }
  return true;
}

/// "Winning chances fell from 54% to 41%." — the number that actually
/// describes the damage, for the reason [classify] grades on it.
String _chances(MoveAssessment a) {
  final from = (winProbability(a.scoreBefore) * 100).round();
  final to = (winProbability(a.scoreAfter) * 100).round();
  if (to < from) return 'Winning chances fell from $from% to $to%.';
  if (to > from) return 'Winning chances rose from $from% to $to%.';
  return 'Winning chances held at $from%.';
}
