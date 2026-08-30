import 'dart:ui' as ui;

import 'package:chessmate/features/branding/app_icon.dart';
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

/// The launcher-mask rule, as arithmetic rather than as a comment.
///
/// Untagged on purpose. The golden sheet is where the mark is *judged*, and it
/// is excluded from CI so a Flutter upgrade cannot fail the build over
/// antialiasing; this is the part that must not regress silently, so it runs
/// with the ordinary suite.
void main() {
  /// The bounding box of everything [AppIconForeground] actually paints,
  /// as a fraction of the icon.
  Future<Rect> paintedBounds(WidgetTester tester, double size) async {
    final key = GlobalKey();
    // Centred, not at the root: the root view imposes tight screen-sized
    // constraints, which override SizedBox and hand back an 800x600 capture
    // with the mark somewhere in the middle of it.
    await tester.pumpWidget(
      Center(
        child: RepaintBoundary(key: key, child: AppIconForeground(size: size)),
      ),
    );
    await tester.pumpAndSettle();

    final boundary =
        key.currentContext!.findRenderObject()! as RenderRepaintBoundary;
    final image = await tester.runAsync(() => boundary.toImage());
    final data = await tester.runAsync(
      () => image!.toByteData(format: ui.ImageByteFormat.rawRgba),
    );
    final pixels = data!.buffer.asUint8List();
    final width = image!.width;
    final height = image.height;

    var left = width, top = height, right = -1, bottom = -1;
    for (var y = 0; y < height; y++) {
      for (var x = 0; x < width; x++) {
        // Alpha only: the mark is one flat colour, and the rest is nothing.
        if (pixels[(y * width + x) * 4 + 3] == 0) continue;
        if (x < left) left = x;
        if (x > right) right = x;
        if (y < top) top = y;
        if (y > bottom) bottom = y;
      }
    }

    // Without this every bound below is vacuously satisfied by an empty
    // capture -- which is exactly how this helper failed the first time.
    expect(right, greaterThanOrEqualTo(0),
        reason: 'nothing was painted: the capture is empty, so the bounds '
            'below would pass without testing anything');

    return Rect.fromLTRB(
        left / width, top / height, right / width, bottom / height);
  }

  testWidgets('the mark stays inside the launcher’s guaranteed-visible zone',
      (tester) async {
    // Android composites the adaptive foreground over its background and masks
    // the pair to whatever shape the launcher likes -- a circle, a squircle, a
    // teardrop. Only the middle two thirds survives all of them, so a mark
    // that spills outside it loses its ears on somebody's home screen.
    const size = 216.0;
    final mark = await paintedBounds(tester, size);

    expect(
      mark.left >= 0.17 &&
          mark.top >= 0.17 &&
          mark.right <= 0.83 &&
          mark.bottom <= 0.83,
      isTrue,
      reason: 'the mark paints outside the middle 66% of the adaptive '
          'foreground and a circular launcher mask will clip it: $mark',
    );
  });

  testWidgets('the mark still fills the icon it is given', (tester) async {
    // The other end of the same rule. Nothing stops a future change from
    // satisfying the mask by shrinking the mark to a speck in a coloured
    // square, which is the failure the inset default already caused once.
    const size = 216.0;
    final mark = await paintedBounds(tester, size);

    expect(
      mark.height,
      greaterThan(0.5),
      reason: 'the mark is only ${(mark.height * 100).round()}% of the icon '
          'tall; below about half it reads as a logo adrift in a square',
    );
  });
}
