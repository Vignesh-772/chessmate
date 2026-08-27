@Tags(['golden'])
library;

import 'package:chessmate/features/branding/app_icon.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// Exports the chosen icon at the size the tooling wants.
///
/// Golden files rather than a design tool: the icon is drawn by the same code
/// that draws the board, so it cannot drift from it, and regenerating is one
/// command rather than somebody remembering which layer to export.
void main() {
  Future<void> render(
    WidgetTester tester,
    Widget child,
    String name,
  ) async {
    tester.view.physicalSize = const Size(1024, 1024);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    // No MaterialApp: its theme paints an opaque background, which would be
    // baked into the adaptive foreground and show as a white square inside
    // every launcher's mask.
    await tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: Center(child: child),
      ),
    );
    await tester.pumpAndSettle();
    await expectLater(find.byType(Center).last, matchesGoldenFile(name));
  }

  testWidgets('the full icon', (tester) async {
    // Square, unmasked: iOS and the Play listing both round it themselves,
    // and a pre-rounded source shows its corners inside their mask.
    await render(
      tester,
      const SizedBox.square(
        dimension: 1024,
        child: AppIcon(option: IconOption.monogram, size: 1024, rounded: false),
      ),
      'goldens/launcher_icon.png',
    );
  });

  testWidgets('the adaptive foreground', (tester) async {
    await render(tester, const AppIconForeground(), 'goldens/launcher_foreground.png');
  });

  testWidgets('the adaptive background', (tester) async {
    await render(tester, const AppIconBackground(), 'goldens/launcher_background.png');
  });
}
