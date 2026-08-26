@Tags(['golden'])
library;

import 'package:chessmate/core/settings.dart';
import 'package:chessmate/features/pieces/clay_piece.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// Renders every piece in both colours on both square shades.
///
/// Not an assertion about pixels so much as a way to actually look at the set:
/// piece art cannot be judged from the path data, and the knight in particular
/// has been wrong twice in ways that were only obvious once drawn.
void main() {
  testWidgets('the whole piece set', (tester) async {
    const roles = [
      Role.king,
      Role.queen,
      Role.rook,
      Role.bishop,
      Role.knight,
      Role.pawn,
    ];

    await tester.pumpWidget(
      MaterialApp(
        debugShowCheckedModeBanner: false,
        home: ColoredBox(
          color: const Color(0xFF10201A),
          child: Center(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (final side in Side.values)
                  for (final light in [true, false])
                    Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        for (final role in roles)
                          PieceOnSquare(
                            role: role,
                            side: side,
                            squareIsLight: light,
                            size: 84,
                          ),
                      ],
                    ),
              ],
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    await expectLater(
      find.byType(Column).first,
      matchesGoldenFile('goldens/piece_sheet.png'),
    );
  });

  testWidgets('the flat set', (tester) async {
    const roles = [
      Role.king,
      Role.queen,
      Role.rook,
      Role.bishop,
      Role.knight,
      Role.pawn,
    ];

    await tester.pumpWidget(
      MaterialApp(
        debugShowCheckedModeBanner: false,
        home: ColoredBox(
          color: const Color(0xFF10201A),
          child: Center(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (final side in Side.values)
                  for (final light in [true, false])
                    Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        for (final role in roles)
                          PieceOnSquare(
                            role: role,
                            side: side,
                            squareIsLight: light,
                            size: 84,
                            style: PieceStyle.flat,
                          ),
                      ],
                    ),
              ],
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    await expectLater(
      find.byType(Column).first,
      matchesGoldenFile('goldens/piece_sheet_flat.png'),
    );
  });
}
