import 'package:chessmate/features/board/chess_board.dart';
import 'package:chessmate/features/tutorial/lesson.dart';
import 'package:chessmate/features/tutorial/tutorial_page.dart';
import 'package:flutter/material.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  pageTests();

  group('every lesson', () {
    test('has a position that parses', () {
      for (final lesson in course) {
        expect(
          () => lesson.position,
          returnsNormally,
          reason: '${lesson.id} has an unparseable FEN',
        );
      }
    });

    test('can actually be passed', () {
      // Hand-authored positions are exactly where this breaks: a lesson whose
      // accepted move is illegal in its own position is unfinishable, and the
      // player has no way to tell that it is our fault rather than theirs.
      for (final lesson in course) {
        final solution = lesson.solution(lesson.position);
        expect(
          solution,
          isNotNull,
          reason: '${lesson.id} has no legal move that satisfies it',
        );
      }
    });

    test('accepts its own solution and rejects an unrelated legal move', () {
      for (final lesson in course) {
        final position = lesson.position;
        final solution = lesson.solution(position)!;
        expect(lesson.accepts(solution), isTrue, reason: lesson.id);

        // Find some other legal move; a lesson that accepts everything teaches
        // nothing.
        NormalMove? other;
        for (final entry in position.legalMoves.entries) {
          for (final to in entry.value.squares) {
            final move = NormalMove(from: entry.key, to: to);
            if (!position.isLegal(move)) continue;
            if (!lesson.accepts(move)) {
              other = move;
              break;
            }
          }
          if (other != null) break;
        }
        expect(
          other,
          isNotNull,
          reason: '${lesson.id} accepts every legal move, so it asks nothing',
        );
      }
    });

    test('has unique ids', () {
      final ids = {for (final l in course) l.id};
      expect(ids.length, course.length);
    });

    test('says what was learned, not just "correct"', () {
      for (final lesson in course) {
        expect(lesson.success.length, greaterThan(20), reason: lesson.id);
        expect(lesson.instruction.length, greaterThan(20), reason: lesson.id);
      }
    });
  });

  group('specific rules', () {
    test('the promotion lesson demands a queen, not any promotion', () {
      final lesson = course.firstWhere((l) => l.id == 'promotion');
      final position = lesson.position;
      expect(
        lesson.accepts(NormalMove.fromUci('a7a8q')),
        isTrue,
      );
      expect(
        lesson.accepts(NormalMove.fromUci('a7a8n')),
        isFalse,
        reason: 'underpromotion passes the move but misses the point',
      );
      expect(position.isLegal(NormalMove.fromUci('a7a8n')), isTrue,
          reason: 'and it really is a legal move, which is why this matters');
    });

    test('the en passant lesson is set up so the capture is available', () {
      final lesson = course.firstWhere((l) => l.id == 'en_passant');
      expect(lesson.position.epSquare, Square.d6);
      expect(lesson.position.isLegal(NormalMove.fromUci('e5d6')), isTrue);
    });

    test('the checkmate lesson really is mate in one', () {
      final lesson = course.firstWhere((l) => l.id == 'checkmate');
      final after = lesson.position.play(NormalMove.fromUci('a1a8'));
      expect(after.isCheckmate, isTrue, reason: 'or it is not a mate lesson');
    });

    test('the check lesson starts the king actually in check', () {
      final lesson = course.firstWhere((l) => l.id == 'check');
      expect(lesson.position.isCheck, isTrue);
    });

    test('the castling lesson has both castles available', () {
      final lesson = course.firstWhere((l) => l.id == 'castling');
      expect(lesson.position.isLegal(NormalMove.fromUci('e1g1')), isTrue);
      expect(lesson.position.isLegal(NormalMove.fromUci('e1c1')), isTrue);
    });
  });

  group('progress', () {
    setUp(() {
      SharedPreferences.setMockInitialValues({});
      TutorialProgress.instance.resetForTesting();
    });

    test('remembers what has been done', () async {
      final progress = TutorialProgress.instance;
      await progress.load();
      expect(progress.next?.id, course.first.id);

      await progress.markDone(course.first.id);
      expect(progress.completed, 1);
      expect(progress.next?.id, course[1].id);

      progress.resetForTesting();
      await progress.load();
      expect(progress.isDone(course.first.id), isTrue,
          reason: 'progress must survive a restart');
    });

    test('knows when the course is finished', () async {
      final progress = TutorialProgress.instance;
      await progress.load();
      for (final lesson in course) {
        await progress.markDone(lesson.id);
      }
      expect(progress.finished, isTrue);
      expect(progress.next, isNull);
    });
  });
}

/// Widget-level: a lesson is passed by making the move, not by reading.
void pageTests() {
  Offset squareCentre(WidgetTester tester, String square) {
    final rect = tester.getRect(find.byType(ChessBoard));
    final sq = Square.parse(square)!;
    final side = rect.width / 8;
    final file = sq.value & 7;
    final rank = sq.value >> 3;
    return rect.topLeft + Offset((file + 0.5) * side, (7 - rank + 0.5) * side);
  }

  testWidgets('making the right move passes the lesson', (tester) async {
    SharedPreferences.setMockInitialValues({});
    TutorialProgress.instance.resetForTesting();

    // The capture lesson: one accepted move, so the assertion is unambiguous.
    final lesson = course.firstWhere((l) => l.id == 'capture');
    await tester.pumpWidget(
      MaterialApp(home: TutorialPage(lessons: [lesson])),
    );
    await tester.pumpAndSettle();

    expect(find.textContaining('Take the black rook'), findsOneWidget);

    await tester.tapAt(squareCentre(tester, 'd1'));
    await tester.pumpAndSettle();
    await tester.tapAt(squareCentre(tester, 'd4'));
    await tester.pumpAndSettle();

    expect(find.textContaining('Capturing is never compulsory'), findsOneWidget);
    expect(find.text('Finish'), findsOneWidget);
    expect(TutorialProgress.instance.isDone('capture'), isTrue);
  });

  testWidgets('a wrong move is refused and the board does not change',
      (tester) async {
    // The board must not play a move that misses the point: leaving the player
    // somewhere the instruction no longer describes is worse than refusing.
    SharedPreferences.setMockInitialValues({});
    TutorialProgress.instance.resetForTesting();

    final lesson = course.firstWhere((l) => l.id == 'capture');
    await tester.pumpWidget(
      MaterialApp(home: TutorialPage(lessons: [lesson])),
    );
    await tester.pumpAndSettle();

    // A legal queen move that is not the capture.
    await tester.tapAt(squareCentre(tester, 'd1'));
    await tester.pumpAndSettle();
    await tester.tapAt(squareCentre(tester, 'd2'));
    await tester.pumpAndSettle();

    expect(find.textContaining('Not that one'), findsOneWidget);
    expect(TutorialProgress.instance.isDone('capture'), isFalse);

    final board = tester.widget<ChessBoard>(find.byType(ChessBoard));
    expect(board.position.board.roleAt(Square.d1), Role.queen,
        reason: 'the queen must still be where it started');
  });

  testWidgets('"Show me" plays it and says to try it yourself', (tester) async {
    SharedPreferences.setMockInitialValues({});
    TutorialProgress.instance.resetForTesting();

    final lesson = course.firstWhere((l) => l.id == 'capture');
    await tester.pumpWidget(
      MaterialApp(home: TutorialPage(lessons: [lesson])),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.text('Show me'));
    await tester.pumpAndSettle();

    expect(find.textContaining('Try it yourself'), findsOneWidget);
  });
}
