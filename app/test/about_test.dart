import 'package:chessmate/features/about/about_page.dart';
import 'package:chessmate/features/about/app_version.dart';
import 'package:chessmate/features/about/debug_page.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('the version', () {
    test('reads as a person would write it', () {
      const version = AppVersion(
        name: '1.2.3',
        build: '34',
        packageName: 'in.vickapp.chessmate',
        apiBaseUrl: 'https://api.chessmate.vickyapp.in',
      );
      expect(version.full, '1.2.3 (34)');
    });

    testWidgets('is shown even when the platform will not say what it is',
        (tester) async {
      // No plugin is registered in a widget test, so PackageInfo throws. A
      // build that cannot report its own version is still a build somebody is
      // playing on, and About must open rather than crash.
      await tester.pumpWidget(const MaterialApp(home: AboutPage()));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));

      expect(find.text('ChessMate'), findsOneWidget);
      expect(find.text('About'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });

    testWidgets('credits the licence the app inherits', (tester) async {
      // Stockfish is why the client is GPL. Somebody reading About should be
      // able to find that out, and it is a licence condition besides.
      await tester.pumpWidget(const MaterialApp(home: AboutPage()));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));

      expect(find.text('Stockfish 11'), findsOneWidget);
      expect(find.textContaining('GPL-3.0'), findsOneWidget);
    });
  });

  group('the diagnostics screen', () {
    // PackageInfo throws in a widget test, so About falls back to its own
    // constants — which still carry a package name and a server, and are what
    // these tests assert are not on screen.
    Future<void> openAbout(WidgetTester tester) async {
      await tester.pumpWidget(const MaterialApp(home: AboutPage()));
      // AppVersion.load() is real async work behind a platform channel that is
      // not registered here. It has to be let run on real time inside
      // runAsync; pumping alone advances a fake clock the future is not
      // waiting on, and the version block never renders.
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 50)),
      );
      await tester.pump();
    }

    testWidgets('keeps the server and the package name off the About screen',
        (tester) async {
      // These are noise to a player and detail to a developer. About is for
      // the player; the tap-gated screen is for the developer.
      await openAbout(tester);

      expect(find.text('Package'), findsNothing);
      expect(find.text('Server'), findsNothing);
      expect(find.textContaining('in.vickapp.chessmate'), findsNothing);
      expect(find.textContaining('localhost:8080'), findsNothing);
      expect(find.text('Version'), findsOneWidget);
    });

    testWidgets('opens once the version is tapped enough times',
        (tester) async {
      await openAbout(tester);

      // The version appears twice: the large line under the wordmark, which is
      // the tap target, and the Version row below it.
      final target = find.descendant(
        of: find.byType(GestureDetector),
        matching: find.textContaining('('),
      );

      for (var tap = 0; tap < DebugPage.tapsToOpen; tap++) {
        await tester.tap(target.first, warnIfMissed: false);
        await tester.pump();
      }
      await tester.pumpAndSettle();

      expect(find.text('Diagnostics'), findsOneWidget);
      expect(find.text('Server'), findsOneWidget,
          reason: 'the detail removed from About has to be somewhere');
    });

    testWidgets('stays shut for somebody merely prodding the screen',
        (tester) async {
      await openAbout(tester);

      final target = find.descendant(
        of: find.byType(GestureDetector),
        matching: find.textContaining('('),
      );
      for (var tap = 0; tap < DebugPage.tapsToOpen - 1; tap++) {
        await tester.tap(target.first, warnIfMissed: false);
        await tester.pump();
      }
      await tester.pump(const Duration(seconds: 1));

      expect(find.text('Diagnostics'), findsNothing);
    });
  });
}
