import 'package:dartchess/dartchess.dart';

import '../../core/chess/moves.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// One step of the course: a position, something to do, and why.
///
/// A lesson accepts either any legal move by one piece — which is how you
/// teach "this is how a rook moves" without insisting on one particular rook
/// move — or a specific list, for the lessons where only one move makes the
/// point.
class Lesson {
  const Lesson({
    required this.id,
    required this.title,
    required this.instruction,
    required this.fen,
    this.fromSquare,
    this.accepted = const [],
    this.hint,
    required this.success,
  });

  final String id;
  final String title;

  /// What to do, in the second person and in plain words.
  final String instruction;
  final String fen;

  /// Accept any legal move by the piece standing here.
  final String? fromSquare;

  /// Or accept exactly these, in UCI.
  final List<String> accepted;

  final String? hint;

  /// What the player has just learned, said once they have done it.
  final String success;

  Position get position => Chess.fromSetup(Setup.parseFen(fen));

  bool accepts(NormalMove move) {
    final from = fromSquare;
    if (from != null) return move.from == Square.parse(from);
    // A promotion is offered as four moves; accepting the square pair alone
    // would let a lesson about promotion be passed by promoting to a knight.
    return accepted.contains(move.uci);
  }

  /// A move that satisfies the lesson, for the "show me" button and for the
  /// test that proves every lesson is passable.
  ///
  /// Uses the app's own move generator rather than dartchess's raw one. That
  /// matters for exactly one lesson: dartchess enumerates castling as the king
  /// taking its own rook (`e1h1`), so a castling lesson written in the standard
  /// `e1g1` form is unpassable against the raw list -- and unpassable in a way
  /// the player would read as their own mistake.
  NormalMove? solution(Position position) {
    for (final move in legalMoves(position)) {
      if (accepts(move)) return move;
    }
    return null;
  }
}

/// The built-in course.
///
/// Ordered by what somebody needs first, not by piece value: how a piece moves,
/// then capturing, then the three rules that surprise everybody — check,
/// castling and en passant — then the one that ends the game.
const course = <Lesson>[
  Lesson(
    id: 'pawn',
    title: 'The pawn',
    instruction:
        'Pawns walk forward one square, and may go two on their first move. '
        'They never move backwards. Move the pawn.',
    fen: '7k/8/8/8/8/8/4P3/4K3 w - - 0 1',
    fromSquare: 'e2',
    success: 'That is the only piece that cannot retreat. Every pawn move is '
        'permanent.',
  ),
  Lesson(
    id: 'rook',
    title: 'The rook',
    instruction:
        'Rooks travel in straight lines: along a rank or up and down a file, '
        'as far as they like. Move the rook.',
    fen: '7k/8/8/8/8/8/8/R3K3 w - - 0 1',
    fromSquare: 'a1',
    success: 'Rooks are at their best on open files, where nothing blocks the '
        'line.',
  ),
  Lesson(
    id: 'bishop',
    title: 'The bishop',
    instruction:
        'Bishops travel diagonally. Each one is stuck on the colour it starts '
        'on, for the whole game. Move the bishop.',
    fen: '7k/8/8/8/8/8/8/2B1K3 w - - 0 1',
    fromSquare: 'c1',
    success: 'That bishop will only ever stand on a dark square. The pair of '
        'them together covers everything.',
  ),
  Lesson(
    id: 'queen',
    title: 'The queen',
    instruction:
        'The queen does both: straight lines and diagonals, any distance. '
        'Move the queen.',
    fen: '7k/8/8/8/8/8/8/3QK3 w - - 0 1',
    fromSquare: 'd1',
    success: 'The strongest piece on the board — which is exactly why losing '
        'her usually loses the game.',
  ),
  Lesson(
    id: 'knight',
    title: 'The knight',
    instruction:
        'Knights move in an L: two squares one way, then one across. They are '
        'the only piece that jumps over others. Move the knight.',
    fen: '7k/8/8/8/8/8/PPPPPPPP/RNBQKBNR w KQ - 0 1',
    fromSquare: 'g1',
    hint: 'It can leap straight over the pawns in front of it.',
    success: 'It jumped the pawn wall. That is why knights are the first '
        'pieces out in most openings.',
  ),
  Lesson(
    id: 'capture',
    title: 'Taking a piece',
    instruction:
        'You capture by moving onto the square an enemy piece stands on. It '
        'comes off the board. Take the black rook.',
    fen: '7k/8/8/8/3r4/8/8/3QK3 w - - 0 1',
    accepted: ['d1d4'],
    hint: 'Your queen already looks straight up the d-file at it.',
    success: 'Capturing is never compulsory in chess — but taking a rook for '
        'nothing usually is.',
  ),
  Lesson(
    id: 'check',
    title: 'Getting out of check',
    instruction:
        'Your king is attacked. You may never leave it attacked, so you have '
        'three options: move the king, block the line, or take the attacker. '
        'Take the attacker.',
    fen: '4k3/R7/8/8/8/8/8/r3K3 w - - 0 1',
    accepted: ['a7a1'],
    hint: 'Your rook looks straight down the a-file at it.',
    success: 'Running is one answer; removing the problem is usually the '
        'better one.',
  ),
  Lesson(
    id: 'castling',
    title: 'Castling',
    instruction:
        'Once per game the king may jump two squares towards a rook, and the '
        'rook hops over to the other side. It tucks the king away and brings '
        'the rook out. Castle.',
    fen: 'r3k2r/pppppppp/8/8/8/8/PPPPPPPP/R3K2R w KQkq - 0 1',
    accepted: ['e1g1', 'e1c1'],
    hint: 'Move the king two squares — either way works here.',
    success: 'The safest your king will ever be, and it develops a rook at the '
        'same time.',
  ),
  Lesson(
    id: 'en_passant',
    title: 'En passant',
    instruction:
        'A pawn that jumps two squares past an enemy pawn can be taken as if '
        'it had only moved one — but only on the very next move. Take the '
        'black pawn.',
    fen: '7k/8/8/3pP3/8/8/8/4K3 w - d6 0 1',
    accepted: ['e5d6'],
    hint: 'Capture diagonally onto d6, the square it skipped over.',
    success: 'The one capture that lands on an empty square. Miss it this move '
        'and the chance is gone.',
  ),
  Lesson(
    id: 'promotion',
    title: 'Promotion',
    instruction:
        'A pawn that reaches the far end becomes any piece you choose. Almost '
        'always a queen. Promote the pawn.',
    fen: '7k/P7/8/8/8/8/8/4K3 w - - 0 1',
    accepted: ['a7a8q'],
    hint: 'Push it to a8 and take the queen.',
    success: 'You can have as many queens as you have pawns. Most games never '
        'get that far.',
  ),
  Lesson(
    id: 'checkmate',
    title: 'Checkmate',
    instruction:
        'Checkmate is check with no way out — and it ends the game at once. '
        'Mate the black king in one move.',
    fen: '6k1/5ppp/8/8/8/8/8/R3R1K1 w - - 0 1',
    accepted: ['a1a8'],
    hint: 'The back rank is bare and those pawns have nowhere to go.',
    success: 'That is the whole object of the game. Everything else is '
        'preparation for it.',
  ),
];

/// Which lessons have been done, kept on the device.
class TutorialProgress {
  TutorialProgress._();

  static final TutorialProgress instance = TutorialProgress._();

  static const _key = 'tutorial_done';

  Set<String> _done = {};
  bool _loaded = false;

  Set<String> get done => _done;

  bool isDone(String id) => _done.contains(id);

  /// How far through the course, for the badge on the home screen.
  int get completed => course.where((l) => _done.contains(l.id)).length;

  bool get finished => completed >= course.length;

  Lesson? get next {
    for (final lesson in course) {
      if (!_done.contains(lesson.id)) return lesson;
    }
    return null;
  }

  Future<void> load() async {
    if (_loaded) return;
    try {
      final prefs = await SharedPreferences.getInstance();
      _done = (prefs.getStringList(_key) ?? const []).toSet();
    } on Object {
      _done = {};
    }
    _loaded = true;
  }

  Future<void> markDone(String id) async {
    _done = {..._done, id};
    try {
      final prefs = await SharedPreferences.getInstance();
      await prefs.setStringList(_key, _done.toList());
    } on Object {
      // Progress is a convenience. Losing it costs a repeat, not a failure.
    }
  }

  Future<void> reset() async {
    _done = {};
    final prefs = await SharedPreferences.getInstance();
    await prefs.remove(_key);
  }

  void resetForTesting() {
    _done = {};
    _loaded = false;
  }
}
