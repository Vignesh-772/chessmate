import 'package:chessmate/features/about/about_page.dart';
import 'package:chessmate/features/about/app_version.dart';
import 'package:chessmate/features/about/debug_page.dart';
import 'package:chessmate/core/auth/auth_client.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() => SharedPreferences.setMockInitialValues({}));
  storeReviewAccessTests();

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

/// The one place email sign-in still exists, and the reasons it is there.
void storeReviewAccessTests() {
  const version = AppVersion(
    name: '1.0.0',
    build: '63',
    packageName: 'in.vickapp.chessmate',
    apiBaseUrl: 'https://api.chessmate.vickyapp.in',
  );

  AuthClient authWith(int status, {String body = '{}'}) => AuthClient(
        baseUrl: 'https://example.invalid',
        httpClient: MockClient((_) async => http.Response(body, status)),
      );

  /// Pumps diagnostics and scrolls to the bottom, where the sign-in lives —
  /// the list is long enough that the section is off-screen on first paint.
  Future<void> pumpDebug(WidgetTester tester, {AuthClient? auth}) async {
    await tester.pumpWidget(
      MaterialApp(home: DebugPage(version: version, auth: auth)),
    );
    await tester.pumpAndSettle();
    await tester.drag(find.byType(ListView), const Offset(0, -600));
    await tester.pumpAndSettle();
  }

  group('store review access', () {
    testWidgets('is not offered anywhere a player will find it',
        (tester) async {
      // The whole point of moving it here: a player who signs in with Google
      // must never then be asked about an email. If this appears on About
      // itself, that has happened again.
      await tester.pumpWidget(const MaterialApp(home: AboutPage()));
      await tester.pump(const Duration(milliseconds: 100));

      expect(find.text('Sign in with email'), findsNothing);
      expect(find.text('Store review access'), findsNothing);
    });

    testWidgets('is absent from diagnostics with no session to act on',
        (tester) async {
      await pumpDebug(tester);
      expect(find.text('Store review access'), findsNothing);
    });

    testWidgets('opens a form once diagnostics has one', (tester) async {
      await pumpDebug(tester, auth: authWith(200));
      expect(find.text('Store review access'), findsOneWidget);

      await tester.tap(find.widgetWithText(OutlinedButton, 'Sign in with email'));
      await tester.pumpAndSettle();

      expect(find.byType(TextField), findsNWidgets(2));
    });

    testWidgets('shows the server\'s own words when it refuses',
        (tester) async {
      // A reviewer who mistypes a password has to be told that, not "something
      // went wrong" — they get one attempt at understanding before they fail
      // the submission.
      final auth = authWith(
        401,
        body: '{"error":"bad_credentials",'
            '"message":"That email and password do not match an account."}',
      );
      await pumpDebug(tester, auth: auth);
      await tester.tap(find.widgetWithText(OutlinedButton, 'Sign in with email'));
      await tester.pumpAndSettle();

      await tester.enterText(find.byType(TextField).first, 'a@b.test');
      await tester.enterText(find.byType(TextField).last, 'wrong');
      await tester.tap(find.widgetWithText(FilledButton, 'Sign in'));
      await tester.pumpAndSettle();

      expect(
        find.text('That email and password do not match an account.'),
        findsOneWidget,
      );
    });
  });
}
