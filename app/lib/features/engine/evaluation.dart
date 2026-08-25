import 'package:dartchess/dartchess.dart';

/// Static evaluation in centipawns, always from White's point of view.
///
/// Material plus piece-square tables, tapered between a middlegame and an
/// endgame king table. This is deliberately simple: the difficulty ladder gets
/// its range from search depth and deliberate mistakes, not from evaluation
/// sophistication, and a simple evaluation is one we can reason about when a
/// level plays oddly.

const centipawnValues = <Role, int>{
  Role.pawn: 100,
  Role.knight: 320,
  Role.bishop: 330,
  Role.rook: 500,
  Role.queen: 900,
  Role.king: 0,
};

/// Score treated as "mate found". Kept well below the int range so that
/// mate-distance adjustments cannot overflow.
const mateScore = 100000;

// Tables are written rank-8-first (index 0 is a8) because that is how they are
// conventionally published and how they read on the page.
const _pawnTable = <int>[
  0,
  0,
  0,
  0,
  0,
  0,
  0,
  0,
  50,
  50,
  50,
  50,
  50,
  50,
  50,
  50,
  10,
  10,
  20,
  30,
  30,
  20,
  10,
  10,
  5,
  5,
  10,
  25,
  25,
  10,
  5,
  5,
  0,
  0,
  0,
  20,
  20,
  0,
  0,
  0,
  5,
  -5,
  -10,
  0,
  0,
  -10,
  -5,
  5,
  5,
  10,
  10,
  -20,
  -20,
  10,
  10,
  5,
  0,
  0,
  0,
  0,
  0,
  0,
  0,
  0,
];

const _knightTable = <int>[
  -50,
  -40,
  -30,
  -30,
  -30,
  -30,
  -40,
  -50,
  -40,
  -20,
  0,
  0,
  0,
  0,
  -20,
  -40,
  -30,
  0,
  10,
  15,
  15,
  10,
  0,
  -30,
  -30,
  5,
  15,
  20,
  20,
  15,
  5,
  -30,
  -30,
  0,
  15,
  20,
  20,
  15,
  0,
  -30,
  -30,
  5,
  10,
  15,
  15,
  10,
  5,
  -30,
  -40,
  -20,
  0,
  5,
  5,
  0,
  -20,
  -40,
  -50,
  -40,
  -30,
  -30,
  -30,
  -30,
  -40,
  -50,
];

const _bishopTable = <int>[
  -20,
  -10,
  -10,
  -10,
  -10,
  -10,
  -10,
  -20,
  -10,
  0,
  0,
  0,
  0,
  0,
  0,
  -10,
  -10,
  0,
  5,
  10,
  10,
  5,
  0,
  -10,
  -10,
  5,
  5,
  10,
  10,
  5,
  5,
  -10,
  -10,
  0,
  10,
  10,
  10,
  10,
  0,
  -10,
  -10,
  10,
  10,
  10,
  10,
  10,
  10,
  -10,
  -10,
  5,
  0,
  0,
  0,
  0,
  5,
  -10,
  -20,
  -10,
  -10,
  -10,
  -10,
  -10,
  -10,
  -20,
];

const _rookTable = <int>[
  0,
  0,
  0,
  0,
  0,
  0,
  0,
  0,
  5,
  10,
  10,
  10,
  10,
  10,
  10,
  5,
  -5,
  0,
  0,
  0,
  0,
  0,
  0,
  -5,
  -5,
  0,
  0,
  0,
  0,
  0,
  0,
  -5,
  -5,
  0,
  0,
  0,
  0,
  0,
  0,
  -5,
  -5,
  0,
  0,
  0,
  0,
  0,
  0,
  -5,
  -5,
  0,
  0,
  0,
  0,
  0,
  0,
  -5,
  0,
  0,
  0,
  5,
  5,
  0,
  0,
  0,
];

const _queenTable = <int>[
  -20,
  -10,
  -10,
  -5,
  -5,
  -10,
  -10,
  -20,
  -10,
  0,
  0,
  0,
  0,
  0,
  0,
  -10,
  -10,
  0,
  5,
  5,
  5,
  5,
  0,
  -10,
  -5,
  0,
  5,
  5,
  5,
  5,
  0,
  -5,
  0,
  0,
  5,
  5,
  5,
  5,
  0,
  -5,
  -10,
  5,
  5,
  5,
  5,
  5,
  0,
  -10,
  -10,
  0,
  5,
  0,
  0,
  0,
  0,
  -10,
  -20,
  -10,
  -10,
  -5,
  -5,
  -10,
  -10,
  -20,
];

const _kingMiddlegameTable = <int>[
  -30,
  -40,
  -40,
  -50,
  -50,
  -40,
  -40,
  -30,
  -30,
  -40,
  -40,
  -50,
  -50,
  -40,
  -40,
  -30,
  -30,
  -40,
  -40,
  -50,
  -50,
  -40,
  -40,
  -30,
  -30,
  -40,
  -40,
  -50,
  -50,
  -40,
  -40,
  -30,
  -20,
  -30,
  -30,
  -40,
  -40,
  -30,
  -30,
  -20,
  -10,
  -20,
  -20,
  -20,
  -20,
  -20,
  -20,
  -10,
  20,
  20,
  0,
  0,
  0,
  0,
  20,
  20,
  20,
  30,
  10,
  0,
  0,
  10,
  30,
  20,
];

const _kingEndgameTable = <int>[
  -50,
  -40,
  -30,
  -20,
  -20,
  -30,
  -40,
  -50,
  -30,
  -20,
  -10,
  0,
  0,
  -10,
  -20,
  -30,
  -30,
  -10,
  20,
  30,
  30,
  20,
  -10,
  -30,
  -30,
  -10,
  30,
  40,
  40,
  30,
  -10,
  -30,
  -30,
  -10,
  30,
  40,
  40,
  30,
  -10,
  -30,
  -30,
  -10,
  20,
  30,
  30,
  20,
  -10,
  -30,
  -30,
  -30,
  0,
  0,
  0,
  0,
  -30,
  -30,
  -50,
  -30,
  -30,
  -30,
  -30,
  -30,
  -30,
  -50,
];

const _tables = <Role, List<int>>{
  Role.pawn: _pawnTable,
  Role.knight: _knightTable,
  Role.bishop: _bishopTable,
  Role.rook: _rookTable,
  Role.queen: _queenTable,
};

/// Non-pawn material below this (per side, centipawns) counts as an endgame,
/// where the king should march toward the centre rather than hide.
const _endgameThreshold = 1300;

/// Table lookup for [square] as seen by [side].
///
/// Tables are written from White's perspective with a8 first, so White reads
/// them mirrored vertically and Black reads them directly.
int _tableValue(List<int> table, Square square, Side side) {
  final file = square.value & 7;
  final rank = square.value >> 3;
  final index = side == Side.white ? (7 - rank) * 8 + file : rank * 8 + file;
  return table[index];
}

/// Static evaluation of [pos] in centipawns, positive meaning White is better.
int evaluate(Position pos) {
  var score = 0;
  var whiteNonPawn = 0;
  var blackNonPawn = 0;

  Square? whiteKing;
  Square? blackKing;

  for (var i = 0; i < 64; i++) {
    final square = Square(i);
    final piece = pos.board.pieceAt(square);
    if (piece == null) continue;

    final sign = piece.color == Side.white ? 1 : -1;
    final value = centipawnValues[piece.role]!;
    score += sign * value;

    if (piece.role == Role.king) {
      if (piece.color == Side.white) {
        whiteKing = square;
      } else {
        blackKing = square;
      }
      continue;
    }

    if (piece.role != Role.pawn) {
      if (piece.color == Side.white) {
        whiteNonPawn += value;
      } else {
        blackNonPawn += value;
      }
    }

    score += sign * _tableValue(_tables[piece.role]!, square, piece.color);
  }

  // Each king is placed by the phase its *opponent's* material implies: a king
  // is safe to walk forward once the other side lacks the material to punish it.
  if (whiteKing != null) {
    final table = blackNonPawn < _endgameThreshold
        ? _kingEndgameTable
        : _kingMiddlegameTable;
    score += _tableValue(table, whiteKing, Side.white);
  }
  if (blackKing != null) {
    final table = whiteNonPawn < _endgameThreshold
        ? _kingEndgameTable
        : _kingMiddlegameTable;
    score -= _tableValue(table, blackKing, Side.black);
  }

  return score;
}

/// Evaluation from the side-to-move's point of view, which is what a negamax
/// search wants.
int evaluateForSideToMove(Position pos) =>
    pos.turn == Side.white ? evaluate(pos) : -evaluate(pos);
