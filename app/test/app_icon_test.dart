@Tags(['golden'])
library;

import 'package:chessmate/features/branding/app_icon.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// Renders every icon candidate large, small, and tinted flat.
///
/// Small is the one that matters. An icon is chosen at 200 pixels in a review
/// and lived with at 48 on a home screen, and the two do not always agree.
///
/// The monochrome row is the third disagreement. Android 13 themed icons tint
/// the adaptive foreground to a single colour, so any mark whose parts are
/// told apart by colour rather than by shape collapses there and nowhere else.
/// The monogram this replaced passed both other rows and failed this one.
void main() {
  testWidgets('icon candidates', (tester) async {
    tester.view.physicalSize = const Size(760, 720);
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
                          AppIcon(option: option, size: 190),
                          const SizedBox(height: 10),
                          SizedBox(
                            width: 190,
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
                const SizedBox(height: 30),
                const Text(
                  'tinted flat, the way a themed icon shows the mark',
                  style: TextStyle(color: Colors.white70, fontSize: 12),
                ),
                const SizedBox(height: 12),
                const Row(
                  mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                  children: [_Monochrome(size: 96), _Monochrome(size: 48)],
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

/// The adaptive foreground alone, tinted to one colour on a launcher ground.
///
/// Drawn from [AppIconForeground] rather than [AppIcon] because that is the
/// file Android actually tints: the background half is discarded, and only the
/// silhouette survives.
class _Monochrome extends StatelessWidget {
  const _Monochrome({required this.size});

  final double size;

  @override
  Widget build(BuildContext context) => ClipRRect(
        borderRadius: BorderRadius.circular(size * 0.22),
        child: ColoredBox(
          color: const Color(0xFFC3D0C8),
          child: ColorFiltered(
            colorFilter: const ColorFilter.mode(Color(0xFF14251D), BlendMode.srcIn),
            child: AppIconForeground(size: size),
          ),
        ),
      );
}
