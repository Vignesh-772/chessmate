import 'package:chessmate/core/chess/moves.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/engine/engine_adapter.dart';
import 'package:chessmate/features/puzzles/puzzle.dart';
import 'package:chessmate/features/board/chess_board.dart';
import 'package:chessmate/features/puzzles/puzzle_page.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('the built-in set', () {
    test('loads', () async {
      final puzzles = await PuzzleStore.instance.builtIn();
      expect(puzzles, isNotEmpty);
      for (final p in puzzles) {
        expect(p.name, isNotEmpty);
        expect(p.theme, isNotEmpty);
      }
    });

    test('every solution is a legal move in its position', () async {
      for (final puzzle in await PuzzleStore.instance.builtIn()) {
        final legal = legalMovesUci(puzzle.position);
        expect(legal, contains(puzzle.solution),
            reason: '${puzzle.name}: ${puzzle.solution} is not legal');
      }
    });

    test('every position has more than one legal move', () async {
      // A position with one legal move is not a puzzle.
      for (final puzzle in await PuzzleStore.instance.builtIn()) {
        expect(legalMoves(puzzle.position).length, greaterThan(1),
            reason: puzzle.name);
      }
    });

    test('the engine still agrees with every recorded solution', () async {
      // The solutions were derived from the engine, so this pins them: a change
      // to search or evaluation that would silently mark a correct answer wrong
      // fails here instead of in front of a player.
      final engine = DartEngine();
      for (final puzzle in await PuzzleStore.instance.builtIn()) {
        final result = await engine.search(
          puzzle.position,
          limits: const SearchLimits(depth: 5),
          multiPv: 2,
        );
        expect(result.best!.move.uci, puzzle.solution,
            reason: '${puzzle.name}: engine now prefers '
                '${result.best!.move.uci} over ${puzzle.solution}');
        expect(result.best!.score - result.ranked[1].score, greaterThan(200),
            reason: '${puzzle.name}: the solution is no longer clearly best');
      }
    });
  });

  group('the daily puzzle', () {
    test('is the same all day and different across days', () async {
      final store = PuzzleStore.instance;
      final monday = DateTime.utc(2026, 3, 2, 9);
      final mondayLate = DateTime.utc(2026, 3, 2, 23);
      expect((await store.daily(monday))!.fen,
          (await store.daily(mondayLate))!.fen,
          reason: 'reopening the app must not reroll the puzzle');

      // Across a full cycle every built-in puzzle comes up exactly once.
      final all = await store.builtIn();
      final seen = <String>{};
      for (var i = 0; i < all.length; i++) {
        seen.add((await store.daily(DateTime.utc(2026, 3, 2).add(Duration(days: i))))!.fen);
      }
      expect(seen.length, all.length, reason: 'the rotation should not repeat early');
    });
  });

  group('mistakes saved from your own games', () {
    setUp(() => SharedPreferences.setMockInitialValues({}));

    test('are stored and survive a reload', () async {
      final store = PuzzleStore.instance;
      await store.clearSaved();
      await store.save(const Puzzle(
        name: 'Move 12',
        theme: 'Blunder in your game',
        fen: '6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1',
        solution: 'a1a8',
        solutionSan: 'Ra8#',
      ));
      expect(store.saved.length, 1);

      await store.loadSaved();
      expect(store.saved.length, 1);
      expect(store.saved.first.solution, 'a1a8');
    });

    test('the same position is not saved twice', () async {
      final store = PuzzleStore.instance;
      await store.clearSaved();
      const puzzle = Puzzle(
        name: 'Move 12',
        theme: 'Blunder in your game',
        fen: '6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1',
        solution: 'a1a8',
        solutionSan: 'Ra8#',
      );
      await store.save(puzzle);
      await store.save(puzzle);
      expect(store.saved.length, 1,
          reason: 'reviewing the same game twice must not duplicate mistakes');
    });
  });

  group('solving', () {
    const puzzle = Puzzle(
      name: 'Back rank',
      theme: 'Mate in one',
      hint: 'His own pawns are the problem.',
      fen: '6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1',
      solution: 'a1a8',
      solutionSan: 'Ra8#',
    );

    Offset centre(WidgetTester tester, String square, Side orientation) {
      final rect = tester.getRect(find.byType(ChessBoard));
      final sq = Square.parse(square)!;
      final side = rect.width / 8;
      final file = sq.value & 7;
      final rank = sq.value >> 3;
      final col = orientation == Side.white ? file : 7 - file;
      final row = orientation == Side.white ? 7 - rank : rank;
      return rect.topLeft + Offset((col + 0.5) * side, (row + 0.5) * side);
    }

    Future<void> playMove(WidgetTester tester, String from, String to) async {
      await tester.tapAt(centre(tester, from, Side.white));
      await tester.pumpAndSettle();
      await tester.tapAt(centre(tester, to, Side.white));
      await tester.pumpAndSettle();
    }

    testWidgets('opens stating who moves and what the theme is', (tester) async {
      await tester.pumpWidget(
          const MaterialApp(home: PuzzlePage(puzzles: [puzzle])));
      await tester.pumpAndSettle();
      expect(find.text('White to play and win'), findsOneWidget);
      expect(find.text('Mate in one'), findsOneWidget);
    });

    testWidgets('playing the solution solves it', (tester) async {
      await tester.pumpWidget(
          const MaterialApp(home: PuzzlePage(puzzles: [puzzle])));
      await tester.pumpAndSettle();

      await playMove(tester, 'a1', 'a8');
      expect(find.text('Solved — Ra8#'), findsOneWidget);
      // The board shows the position after the move, so the point is visible.
      expect(tester.widget<ChessBoard>(find.byType(ChessBoard)).interactive,
          isFalse);
    });

    testWidgets('a plausible but wrong move is rejected, and play continues',
        (tester) async {
      await tester.pumpWidget(
          const MaterialApp(home: PuzzlePage(puzzles: [puzzle])));
      await tester.pumpAndSettle();

      // Ra7 is legal and looks active; it is not mate.
      await playMove(tester, 'a1', 'a7');
      expect(find.text('Not that one. Try again.'), findsOneWidget);
      expect(tester.widget<ChessBoard>(find.byType(ChessBoard)).interactive,
          isTrue, reason: 'a wrong answer must not end the puzzle');

      await playMove(tester, 'a1', 'a8');
      expect(find.text('Solved — Ra8#'), findsOneWidget);
    });

    testWidgets('"Show me" reveals the answer', (tester) async {
      await tester.pumpWidget(
          const MaterialApp(home: PuzzlePage(puzzles: [puzzle])));
      await tester.pumpAndSettle();

      await tester.tap(find.text('Show me'));
      await tester.pumpAndSettle();
      expect(find.text('Solved — Ra8#'), findsOneWidget);
      expect(find.text('Done'), findsOneWidget);
    });

    testWidgets('the hint stays hidden until asked for', (tester) async {
      await tester.pumpWidget(
          const MaterialApp(home: PuzzlePage(puzzles: [puzzle])));
      await tester.pumpAndSettle();
      expect(find.text('His own pawns are the problem.'), findsNothing);

      await tester.tap(find.text('Hint'));
      await tester.pumpAndSettle();
      expect(find.text('His own pawns are the problem.'), findsOneWidget);
    });
  });
}
