@Tags(['golden'])
library;

import 'package:chessmate/core/theme.dart';
import 'package:chessmate/features/board/chess_board.dart';
import 'package:chessmate/features/pieces/piece_set.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// The board at the size it is actually played on.
///
/// Piece art that reads at 84 pixels can be mush at 44, which is what a square
/// is on a phone. This is how that gets checked rather than hoped for.
void main() {
  testWidgets('a real position at phone size', (tester) async {
    tester.view.physicalSize = const Size(390 * 3, 390 * 3);
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);

    await tester.pumpWidget(
      MaterialApp(
        debugShowCheckedModeBanner: false,
        home: Center(
          child: SizedBox(
            width: 390,
            height: 390,
            child: ChessBoard(
              position: Chess.fromSetup(
                Setup.parseFen(
                  'r1bqk2r/pppp1ppp/2n2n2/2b1p3/2B1P3/2N2N2/PPPP1PPP/R1BQK2R w KQkq - 6 5',
                ),
              ),
              palette: BoardPalette.tournament,
              lastMove: NormalMove.fromUci('b1c3'),
              interactive: false,
              onMove: (_) {},
            ),
          ),
        ),
      ),
    );
    // The default set is image-backed, and `Image.asset` resolves through the
    // asset bundle asynchronously. Real I/O only happens inside runAsync; pump
    // outside it. Without this the golden is a board with no pieces on it.
    await tester.runAsync(() => PieceSets.fallback.precache());
    await tester.pumpAndSettle();

    await expectLater(
      find.byType(ChessBoard),
      matchesGoldenFile('goldens/board_phone.png'),
    );
  });
}
