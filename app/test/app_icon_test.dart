@Tags(['golden'])
library;

import 'package:chessmate/features/branding/app_icon.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// Renders every icon candidate large and small.
///
/// Small is the one that matters. An icon is chosen at 200 pixels in a review
/// and lived with at 48 on a home screen, and the two do not always agree.
void main() {
  testWidgets('icon candidates', (tester) async {
    tester.view.physicalSize = const Size(1180, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);

    await tester.pumpWidget(
      MaterialApp(
        debugShowCheckedModeBanner: false,
        home: ColoredBox(
          color: const Color(0xFF6E7B74),
          child: Padding(
            padding: const EdgeInsets.all(24),
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                Row(
                  mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                  children: [
                    for (final option in IconOption.values)
                      Column(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          AppIcon(option: option, size: 150),
                          const SizedBox(height: 10),
                          SizedBox(
                            width: 150,
                            child: Text(
                              option.label,
                              textAlign: TextAlign.center,
                              style: const TextStyle(
                                color: Colors.white,
                                fontSize: 13,
                                fontWeight: FontWeight.w700,
                              ),
                            ),
                          ),
                        ],
                      ),
                  ],
                ),
                const SizedBox(height: 30),
                const Text(
                  'the size they are actually lived with',
                  style: TextStyle(color: Colors.white70, fontSize: 12),
                ),
                const SizedBox(height: 12),
                Row(
                  mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                  children: [
                    for (final option in IconOption.values)
                      AppIcon(option: option, size: 48),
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
      matchesGoldenFile('goldens/app_icons.png'),
    );
  });
}
