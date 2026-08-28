@Tags(['golden'])
library;

import 'package:chessmate/features/pieces/clay_piece.dart';
import 'package:chessmate/features/pieces/image_piece_set.dart';
import 'package:chessmate/features/pieces/piece_set.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// Renders every piece in both colours on both square shades.
///
/// Not an assertion about pixels so much as a way to actually look at the set:
/// piece art cannot be judged from the path data, and the knight in particular
/// has been wrong twice in ways that were only obvious once drawn.
void main() {
  pieceSetTests();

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
                            style: PieceRendering.flat,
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

/// The set registry is the seam a swappable or custom set arrives through.
void pieceSetTests() {
  test('every set has a distinct, stable id', () {
    // The id is written into preferences, so a collision or a rename silently
    // moves somebody onto a different set.
    final ids = {for (final set in PieceSets.all) set.id};
    expect(ids.length, PieceSets.all.length);
    expect(ids, containsAll(<String>['clay', 'flat']));
  });

  test('an unknown id falls back rather than leaving an empty board', () {
    // Which is what a preference written by a newer build looks like, or by a
    // set that has since been removed.
    expect(PieceSets.byId('a-set-from-the-future').id, PieceSets.fallback.id);
    expect(PieceSets.byId(null).id, PieceSets.fallback.id);
  });

  test('every set can draw every piece in both colours', () {
    for (final set in PieceSets.all) {
      for (final role in Role.values) {
        for (final side in Side.values) {
          expect(
            () => set.piece(role, side, size: 40),
            returnsNormally,
            reason: '${set.id} cannot draw $role for $side',
          );
        }
      }
    }
  });

  testWidgets('every image set ships all twelve of its assets', (tester) async {
    // A missing asset does not throw, it renders an empty square — so without
    // this a typo in a path is a board with no pieces on it, discovered by a
    // player rather than by CI.
    final sets = PieceSets.all.whereType<ImagePieceSet>().toList();
    expect(sets, isNotEmpty, reason: 'the default set is image-backed');
    for (final set in sets) {
      for (final side in Side.values) {
        for (final role in Role.values) {
          final path = set.assetFor(role, side);
          final bytes = await rootBundle.load(path);
          expect(
            bytes.lengthInBytes,
            greaterThan(0),
            reason: '$path is empty or missing',
          );
        }
      }
    }
  });

  test('a set drawn elsewhere says so', () {
    // Settings renders this, and for most licences — including the one the
    // Staunton artwork ships under — showing it is a condition rather than a
    // courtesy. So the rule is not "nobody has an attribution", it is "exactly
    // the sets we did not draw have one".
    const drawnHere = {'clay', 'flat'};
    for (final set in PieceSets.all) {
      if (drawnHere.contains(set.id)) {
        expect(
          set.attribution,
          isNull,
          reason: '${set.id} is drawn in this repo',
        );
      } else {
        expect(
          set.attribution,
          isNotNull,
          reason: '${set.id} did not come from us and must credit its source',
        );
        expect(set.attribution, isNotEmpty, reason: '${set.id} credit is blank');
      }
    }
  });
}
