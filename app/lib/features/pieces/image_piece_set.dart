import 'dart:async';

import 'package:dartchess/dartchess.dart';
import 'package:flutter/widgets.dart';

import 'piece_set.dart';

/// A set supplied as images rather than as paths.
///
/// [PieceSet.piece] returns a `Widget` rather than a `Path` precisely so a set
/// like this one can exist without the board learning anything new.
///
/// Every asset is drawn onto the same square canvas, standing on the bottom
/// edge, scaled to its true height relative to the king — so `BoxFit.contain`
/// reproduces the set's own proportions and this class never has to know that
/// a pawn is shorter than a rook.
class ImagePieceSet extends PieceSet {
  const ImagePieceSet({
    required this.id,
    required this.name,
    required this.description,
    required this.directory,
    required this.attribution,
  });

  @override
  final String id;

  @override
  final String name;

  @override
  final String description;

  /// The folder under `assets/pieces/`, holding `<side>_<role>.png`.
  final String directory;

  /// Required here, unlike on [PieceSet] where it is nullable.
  ///
  /// A set drawn in this repository may omit it. A set that came from
  /// somewhere else may not: Settings renders this, and for most licences —
  /// including the one these assets ship under — showing it is a condition
  /// rather than a courtesy.
  @override
  final String attribution;

  /// Public so a test can assert every one of these actually ships.
  ///
  /// A missing file does not throw — it renders an empty square — so the only
  /// thing standing between a typo here and a board with no pieces on it is a
  /// test that loads them.
  @visibleForTesting
  String assetFor(Role role, Side side) =>
      'assets/pieces/$directory/'
      '${side == Side.white ? 'light' : 'dark'}_${role.name}.png';

  /// [shadow] is ignored on purpose.
  ///
  /// It exists so a drawn set can put a contact shadow under a piece standing
  /// on a pedestal. This artwork carries its own lighting, and a second shadow
  /// under a piece that already has one reads as a mistake.
  @override
  Widget piece(
    Role role,
    Side side, {
    required double size,
    bool shadow = true,
  }) {
    return SizedBox.square(
      dimension: size,
      child: Image.asset(
        assetFor(role, side),
        fit: BoxFit.contain,
        filterQuality: FilterQuality.medium,
        gaplessPlayback: true,
      ),
    );
  }

  /// Decodes every piece before the board asks for one.
  ///
  /// A drawn set paints on the frame it is asked to. An image set resolves
  /// through the asset bundle, which is asynchronous, so without this the
  /// board's first frame is an empty grid and the pieces appear a frame or two
  /// later. Twelve small PNGs cost a few milliseconds once.
  ///
  /// It is also what makes this set testable: `Image.asset` paints on the
  /// first frame when the image is already in the cache, so a widget test can
  /// await this inside `runAsync` and then pump normally.
  @override
  Future<void> precache() async {
    for (final side in Side.values) {
      for (final role in Role.values) {
        await _resolve(AssetImage(assetFor(role, side)));
      }
    }
  }

  static Future<void> _resolve(ImageProvider provider) {
    final done = Completer<void>();
    final stream = provider.resolve(ImageConfiguration.empty);
    late final ImageStreamListener listener;
    void finish() {
      stream.removeListener(listener);
      if (!done.isCompleted) done.complete();
    }

    listener = ImageStreamListener(
      (_, _) => finish(),
      // Art that will not decode is not worth failing startup over; the board
      // draws an empty square, which is bad, but a crash is worse.
      onError: (_, _) => finish(),
    );
    stream.addListener(listener);
    return done.future;
  }
}
