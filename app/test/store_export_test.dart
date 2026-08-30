@Tags(['export'])
library;

import 'package:chessmate/features/branding/app_icon.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// Writes the Play store brand assets from the widgets the app itself ships.
///
/// Exporting rather than redrawing is the point: a store icon that was hand
/// made in a design tool drifts from the launcher icon the moment either
/// changes, and nobody notices until the listing and the home screen disagree.
///
/// Tagged `export` so it stays out of the normal run — it writes files.
/// Regenerate with:
///   flutter test test/store_export_test.dart --update-goldens --tags export
void main() {
  testWidgets('store icon, 512 square and unrounded', (tester) async {
    // Square on purpose. app_icon.dart: "iOS and the Play listing round it
    // themselves, and a pre-rounded image shows its own corners inside their
    // mask."
    tester.view.physicalSize = const Size(512, 512);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);

    await tester.pumpWidget(
      const Directionality(
        textDirection: TextDirection.ltr,
        child: AppIcon(
          option: IconOption.king,
          size: 512,
          rounded: false,
        ),
      ),
    );
    await tester.pumpAndSettle();

    await expectLater(
      find.byType(AppIcon),
      matchesGoldenFile('../store/icon-512.png'),
    );
  });

  testWidgets('the mark in brass on transparent', (tester) async {
    // For the feature graphic, which composites it over the app's own ground.
    tester.view.physicalSize = const Size(900, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);

    await tester.pumpWidget(
      const Directionality(
        textDirection: TextDirection.ltr,
        child: ColorFiltered(
          colorFilter: ColorFilter.mode(Color(0xFFC9A227), BlendMode.srcIn),
          child: AppIconForeground(size: 900),
        ),
      ),
    );
    await tester.pumpAndSettle();

    await expectLater(
      find.byType(AppIconForeground),
      matchesGoldenFile('../store/king-brass.png'),
    );
  });
}
