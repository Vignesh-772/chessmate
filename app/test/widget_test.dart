// Drives the board the way a player does — by touching squares — rather than
// by calling move APIs, so this covers the coordinate mapping and gesture
// handling that unit tests cannot reach.

import 'package:chessmate/features/board/chess_board.dart';
import 'package:chessmate/features/play_offline/hot_seat_page.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// Screen position of a square's centre, for a white-oriented board.
Offset centreOf(WidgetTester tester, String square) {
  final rect = tester.getRect(find.byType(ChessBoard));
  final sq = Square.parse(square)!;
  final side = rect.width / 8;
  final col = sq.value & 7;
  final row = 7 - (sq.value >> 3);
  return rect.topLeft + Offset((col + 0.5) * side, (row + 0.5) * side);
}

Future<void> tapSquare(WidgetTester tester, String square) async {
  await tester.tapAt(centreOf(tester, square));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('opens on an untouched board with White to move', (tester) async {
    await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));
    expect(find.text('White to move'), findsOneWidget);
    expect(find.text('0 ply'), findsOneWidget);
  });

  testWidgets('tap origin then destination plays a move', (tester) async {
    await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));

    await tapSquare(tester, 'e2');
    await tapSquare(tester, 'e4');

    expect(find.textContaining('e4'), findsOneWidget,
        reason: 'SAN should appear in the move overlay');
    expect(find.text('Black to move'), findsOneWidget);
    expect(find.text('1 ply'), findsOneWidget);
  });

  // Regression guard. onPanStart reports the position where the recogniser
  // ACCEPTED the drag, which is after the touch slop is consumed — roughly a
  // quarter of the way along. Reading the origin square from it picked up g2
  // instead of g1, so dragging a knight moved a pawn. The origin now comes from
  // onPanDown, which fires at the true pointer-down position.
  testWidgets('dragging picks up the piece under the finger, not its neighbour',
      (tester) async {
    await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));

    await tester.dragFrom(
      centreOf(tester, 'g1'),
      centreOf(tester, 'f3') - centreOf(tester, 'g1'),
    );
    await tester.pumpAndSettle();

    expect(find.textContaining('Nf3'), findsOneWidget,
        reason: 'the knight should have moved');
    expect(find.text('g3'), findsNothing, reason: 'the g2 pawn must not have moved');
    expect(find.text('g4'), findsNothing, reason: 'the g2 pawn must not have moved');
    expect(find.text('Black to move'), findsOneWidget);
  });

  testWidgets('an illegal destination is refused and leaves the turn alone',
      (tester) async {
    await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));

    await tapSquare(tester, 'e2');
    await tapSquare(tester, 'e5'); // two squares too far

    expect(find.text('White to move'), findsOneWidget);
    expect(find.text('0 ply'), findsOneWidget);
  });

  testWidgets('takeback restores the previous position', (tester) async {
    await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));

    await tapSquare(tester, 'e2');
    await tapSquare(tester, 'e4');
    expect(find.text('1 ply'), findsOneWidget);

    await tester.tap(find.text('Takeback'));
    await tester.pumpAndSettle();

    expect(find.text('0 ply'), findsOneWidget);
    expect(find.text('White to move'), findsOneWidget);
    expect(find.textContaining('e4'), findsNothing);
  });

  testWidgets('fool\'s mate ends the game and locks the board', (tester) async {
    await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));

    for (final (from, to) in const [
      ('f2', 'f3'),
      ('e7', 'e5'),
      ('g2', 'g4'),
      ('d8', 'h4'),
    ]) {
      await tapSquare(tester, from);
      await tapSquare(tester, to);
    }

    expect(find.text('Black wins by checkmate'), findsOneWidget);

    // The board must ignore input once the game is over.
    await tapSquare(tester, 'e1');
    await tapSquare(tester, 'f2');
    expect(find.text('4 ply'), findsOneWidget,
        reason: "fool's mate is four ply, and the two taps after it must not add a fifth");
  });
}
