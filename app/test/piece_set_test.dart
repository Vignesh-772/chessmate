import 'package:chessmate/features/pieces/image_piece_set.dart';
import 'package:chessmate/features/pieces/piece_set.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// The set registry is the seam a swappable or custom set arrives through.
///
/// The sheet that used to live here rendered every piece to a golden so the art
/// could be looked at. It was removed with the rest of the goldens; what a
/// pixel comparison could never check is exactly what remains below — that the
/// ids are stable, that an unknown one falls back, and that every set can
/// actually draw all twelve pieces.
void main() {
  test('every set has a distinct, stable id', () {
    // The id is written into preferences, so a collision or a rename silently
    // moves somebody onto a different set.
    final ids = {for (final set in PieceSets.all) set.id};
    expect(ids.length, PieceSets.all.length);
    expect(ids, containsAll(<String>['classic', 'walnut', 'clay', 'flat']));
  });

  test('the default set is the one drawn for screens', () {
    // The Staunton image sets are realistic, which at phone size means a
    // king, a queen and a bishop are the same tapering column. A player who
    // never opens Settings must not be handed that board.
    expect(PieceSets.fallback.id, 'classic');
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
        expect(
          set.attribution,
          isNotEmpty,
          reason: '${set.id} credit is blank',
        );
      }
    }
  });
}
