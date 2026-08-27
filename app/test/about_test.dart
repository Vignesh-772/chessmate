import 'package:chessmate/features/about/about_page.dart';
import 'package:chessmate/features/about/app_version.dart';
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
}
