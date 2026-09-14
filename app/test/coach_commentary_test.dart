import 'package:chessmate/features/analysis/game_analyser.dart';
import 'package:chessmate/features/analysis/move_quality.dart';
import 'package:chessmate/features/training/coach_commentary.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';

Position after(List<String> sans) {
  var position = Chess.initial as Position;
  for (final san in sans) {
    position = position.playUnchecked(position.parseSan(san)!);
  }
  return position;
}

NormalMove uci(String s) => NormalMove.fromUci(s);

MoveAssessment graded({
  required Position before,
  required String san,
  required NormalMove move,
  required MoveQuality quality,
  NormalMove? best,
  String? bestSan,
  int scoreBefore = 30,
  int scoreAfter = -30,
  String? note,
  int? mate,
}) => MoveAssessment(
  ply: 0,
  move: move,
  san: san,
  mover: before.turn,
  quality: quality,
  scoreBefore: scoreBefore,
  scoreAfter: scoreAfter,
  bestMove: best,
  bestSan: bestSan,
  note: note,
  mateInForWhite: mate,
);

void main() {
  group('why a move is better', () {
    // Each reason is read off the board, never guessed. The wrong reason is
    // worse than none, so anything unrecognised gets null.
    test('a capture names what it takes', () {
      final pos = after(['e4', 'd5']);
      expect(whyPlay(pos, uci('e4d5')), 'it takes the pawn on d5');
    });

    test('a check says so', () {
      final pos = after(['e4', 'f6', 'd4', 'g5']);
      expect(whyPlay(pos, uci('d1h5')), 'it is checkmate');
      final check = after(['e4', 'e5', 'Nf3', 'd6', 'Bb5']);
      // Bb5+ is check against the king on e8 after ...d6.
      expect(
        whyPlay(check, uci('f1b5')),
        isNull,
        reason: 'not a legal move for the side to move',
      );
      final blackToMove = after(['e4', 'e5', 'Nf3', 'd6', 'Bb5']);
      expect(blackToMove.isCheck, isTrue);
    });

    test('castling is named', () {
      final pos = after(['e4', 'e5', 'Nf3', 'Nc6', 'Bc4', 'Bc5']);
      expect(whyPlay(pos, uci('e1g1')), 'it castles and tucks the king away');
    });

    test('a central pawn push and a developing move are named', () {
      expect(
        whyPlay(Chess.initial, uci('e2e4')),
        'it stakes a claim in the centre',
      );
      expect(whyPlay(Chess.initial, uci('g1f3')), 'it develops the knight');
    });

    test('a quiet move nobody can characterise gets no reason', () {
      expect(whyPlay(Chess.initial, uci('a2a3')), isNull);
    });
  });

  group('the summary', () {
    test('states the cost and never the better move', () {
      final a = graded(
        before: Chess.initial,
        san: 'a3',
        move: uci('a2a3'),
        quality: MoveQuality.inaccuracy,
        best: uci('e2e4'),
        bestSan: 'e4',
        scoreBefore: 40,
        scoreAfter: -60,
        note: 'e4 was stronger.',
      );
      expect(summarize(a), 'Winning chances fell from 54% to 44%.');
    });

    test('still warns about what the move allows', () {
      final a = graded(
        before: Chess.initial,
        san: 'a3',
        move: uci('a2a3'),
        quality: MoveQuality.blunder,
        best: uci('e2e4'),
        bestSan: 'e4',
        note: 'Allows mate in 2.',
      );
      expect(summarize(a), startsWith('Allows mate in 2.'));
      expect(summarize(a), isNot(contains('e4')));
    });

    test('says a best move was best', () {
      final a = graded(
        before: Chess.initial,
        san: 'e4',
        move: uci('e2e4'),
        quality: MoveQuality.best,
      );
      expect(summarize(a), 'That was the strongest move on the board.');
    });
  });

  group('the explanation', () {
    test('says the best move was best, and nothing else', () {
      final a = graded(
        before: Chess.initial,
        san: 'e4',
        move: uci('e2e4'),
        quality: MoveQuality.best,
      );
      expect(
        explain(a, before: Chess.initial),
        'That was the strongest move on the board.',
      );
    });

    test('names the better move, why, and the cost in winning chances', () {
      final a = graded(
        before: Chess.initial,
        san: 'a3',
        move: uci('a2a3'),
        quality: MoveQuality.inaccuracy,
        best: uci('e2e4'),
        bestSan: 'e4',
        scoreBefore: 40,
        scoreAfter: -60,
        note: 'e4 was stronger.',
      );
      expect(
        explain(a, before: Chess.initial),
        'e4 was stronger: it stakes a claim in the centre. '
        'Winning chances fell from 54% to 44%.',
      );
    });

    test('softens the wording when little was lost', () {
      final a = graded(
        before: Chess.initial,
        san: 'Nc3',
        move: uci('b1c3'),
        quality: MoveQuality.excellent,
        best: uci('g1f3'),
        bestSan: 'Nf3',
        scoreBefore: 30,
        scoreAfter: 28,
      );
      expect(
        explain(a, before: Chess.initial),
        startsWith('Nf3 was marginally stronger:'),
      );
    });

    test('a missed mate comes first, and a hanging piece is kept', () {
      final before = after(['f3', 'e5', 'g4']);
      final missed = graded(
        before: before,
        san: 'a6',
        move: uci('a7a6'),
        quality: MoveQuality.blunder,
        best: uci('d8h4'),
        bestSan: 'Qh4#',
        scoreBefore: 100000,
        scoreAfter: 0,
        note: 'Missed mate in 1 with Qh4#.',
      );
      expect(
        explain(missed, before: before),
        startsWith(
          'Missed mate in 1 with Qh4#. Qh4# was stronger: it is checkmate.',
        ),
      );

      final hung = graded(
        before: Chess.initial,
        san: 'a3',
        move: uci('a2a3'),
        quality: MoveQuality.blunder,
        best: uci('e2e4'),
        bestSan: 'e4',
        note: 'Leaves the knight on e5 hanging.',
      );
      expect(
        explain(hung, before: Chess.initial),
        contains('Leaves the knight on e5 hanging.'),
      );
    });
  });
}
