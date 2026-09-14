import 'package:dartchess/dartchess.dart';
import 'package:flutter/widgets.dart';

import 'clay_piece.dart';
import 'image_piece_set.dart';

/// A way of drawing the pieces.
///
/// The seam exists so a set can be swapped without anything above it knowing.
/// Two ship today, both drawn in this repository; the interface is deliberately
/// wider than they need so the ones that do not yet exist can arrive without
/// changing the board:
///
///   * an accurate Staunton set, whether drawn or licensed;
///   * downloadable sets chosen by the player;
///   * a set supplied as SVG or as images rather than as paths.
///
/// [piece] returns a widget rather than a `Path` for exactly that reason. A
/// path-shaped interface would have quietly ruled out every set that is not
/// vector art of ours.
abstract class PieceSet {
  const PieceSet();

  /// Stable across releases: it is what gets written into preferences.
  String get id;

  String get name;
  String get description;

  /// Where the artwork came from and under what terms.
  ///
  /// Null for sets drawn in this repository. Any set that is not ours must
  /// carry this and Settings must show it — an attribution nobody can see is
  /// not an attribution, and it is a licence condition rather than a courtesy.
  String? get attribution => null;

  Widget piece(
    Role role,
    Side side, {
    required double size,
    bool shadow = true,
  });

  /// Loads whatever this set needs before it is first drawn.
  ///
  /// A no-op for a set drawn from paths, which has nothing to load. A set
  /// backed by images has to resolve them through the asset bundle, and doing
  /// that lazily leaves the board empty for its first frames.
  Future<void> precache() async {}
}

/// The moulded set: lit from the upper left, sitting on the square.
class MouldedPieceSet extends PieceSet {
  const MouldedPieceSet();

  @override
  String get id => 'clay';

  @override
  String get name => 'Moulded';

  @override
  String get description => 'Soft, three-dimensional, lit from the left';

  @override
  Widget piece(Role role, Side side, {required double size, bool shadow = true}) =>
      ClayPiece(
        role: role,
        side: side,
        size: size,
        shadow: shadow,
        style: PieceRendering.moulded,
      );
}

/// Flat silhouettes, for reading quickly on a small board.
class FlatPieceSet extends PieceSet {
  const FlatPieceSet();

  @override
  String get id => 'flat';

  @override
  String get name => 'Flat';

  @override
  String get description => 'High-contrast silhouettes, easiest to read quickly';

  @override
  Widget piece(Role role, Side side, {required double size, bool shadow = true}) =>
      ClayPiece(
        role: role,
        side: side,
        size: size,
        shadow: false,
        style: PieceRendering.flat,
      );
}

/// Every set the app can draw with.
///
/// A registry rather than an enum so a set can be added — or eventually
/// downloaded — without every `switch` in the app becoming non-exhaustive.
abstract final class PieceSets {
  /// The Wikipedia and Lichess set, drawn for screens rather than for a table.
  ///
  /// It ships as the default because it settles the complaint every other set
  /// here loses to: at the forty-odd pixels a phone draws a square, a king, a
  /// queen and a bishop drawn as real Staunton turnery are the same tapering
  /// column, told apart by a few pixels at the tip. This set exaggerates the
  /// tells instead — a wide crown, a cross, a slit mitre — and holds every
  /// shape in a heavy outline, so a dark piece on a dark square still has an
  /// edge. The assets are the SVGs rasterised to 300px; see the attribution.
  static const ImagePieceSet classic = ImagePieceSet(
    id: 'classic',
    name: 'Classic',
    description: 'Bold outlines and clear shapes, the set most sites use',
    directory: 'classic',
    attribution: 'Chess piece artwork by Colin M.L. Burnett, CC BY-SA 3.0',
  );

  /// The Staunton artwork, licensed rather than drawn here.
  ///
  /// It was the default until the classic set arrived, because it was the
  /// only set that settled the question the drawn ones kept losing: a knight
  /// that reads as a horse at the size a phone actually draws it. It stays,
  /// because a realistic set is what some players want to look at — but as a
  /// choice, since realism is also what makes its king, queen and bishop
  /// blur together on a small board.
  static const ImagePieceSet walnut = ImagePieceSet(
    id: 'walnut',
    name: 'Walnut',
    description: 'Boxwood against walnut, from the licensed Staunton artwork',
    directory: 'walnut',
    attribution: 'Chess piece artwork by Vecteezy (vecteezy.com)',
  );

  static const ImagePieceSet graphite = ImagePieceSet(
    id: 'graphite',
    name: 'Graphite',
    description: 'The same Staunton set in silver and black',
    directory: 'graphite',
    attribution: 'Chess piece artwork by Vecteezy (vecteezy.com)',
  );

  static const List<PieceSet> all = [
    classic,
    walnut,
    graphite,
    MouldedPieceSet(),
    FlatPieceSet(),
  ];

  static const PieceSet fallback = classic;

  /// The set with this id, or the default.
  ///
  /// An unknown id is not an error: it is what a preference written by a newer
  /// build, or by a set that has since been removed, looks like. Falling back
  /// beats an empty board.
  static PieceSet byId(String? id) {
    for (final set in all) {
      if (set.id == id) return set;
    }
    return fallback;
  }
}
