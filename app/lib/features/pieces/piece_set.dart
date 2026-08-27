import 'package:dartchess/dartchess.dart';
import 'package:flutter/widgets.dart';

import 'clay_piece.dart';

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
  static const List<PieceSet> all = [MouldedPieceSet(), FlatPieceSet()];

  static const PieceSet fallback = MouldedPieceSet();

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
