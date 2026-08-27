@Tags(['golden'])
library;

import 'package:chessmate/features/branding/app_icon.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// One file per candidate, at the size a store listing uses.
void main() {
  for (final option in IconOption.values) {
    testWidgets('icon ${option.name}', (tester) async {
      tester.view.physicalSize = const Size(512, 512);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(
        MaterialApp(
          debugShowCheckedModeBanner: false,
          home: Center(child: AppIcon(option: option, size: 512)),
        ),
      );
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(AppIcon),
        matchesGoldenFile('goldens/icon_${option.name}.png'),
      );

      // And at the size it is actually lived with. Rendered rather than
      // scaled: a 512 image shrunk by a browser looks better than the real
      // thing, which is exactly the wrong way to choose an icon.
      await tester.pumpWidget(
        MaterialApp(
          debugShowCheckedModeBanner: false,
          home: Center(child: AppIcon(option: option, size: 48)),
        ),
      );
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(AppIcon),
        matchesGoldenFile('goldens/icon_${option.name}_48.png'),
      );
    });
  }
}
