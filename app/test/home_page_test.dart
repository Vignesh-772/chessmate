import 'package:chessmate/core/auth/auth_client.dart';
import 'package:chessmate/features/home/home_page.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// An auth client that would fail loudly if anything actually called out.
///
/// Nothing on the landing screen should reach the network before somebody asks
/// to play, and this is what proves it.
AuthClient offlineAuth() => AuthClient(
      baseUrl: 'https://example.invalid',
      httpClient: MockClient((request) async {
        fail('the landing screen must not call ${request.url} on its own');
      }),
    );

Future<void> pumpHome(WidgetTester tester, {int tab = 0}) async {
  await tester.pumpWidget(
    MaterialApp(
      home: HomePage(
        auth: offlineAuth(),
        apiBaseUrl: 'https://example.invalid',
        initialTab: tab,
      ),
    ),
  );
  // Deliberately not pumpAndSettle: the online tab shows an indeterminate
  // spinner while it looks for a saved session, and pumpAndSettle never
  // settles while one of those is on screen. Pumping with a duration is what
  // advances the fake clock the restore future is waiting on.
  await settle(tester);
}

/// Enough frames for a tab change and the session lookup behind it.
Future<void> settle(WidgetTester tester) async {
  for (var i = 0; i < 12; i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() => SharedPreferences.setMockInitialValues({}));

  group('the landing screen', () {
    testWidgets('offers offline and online as two tabs', (tester) async {
      await pumpHome(tester);
      expect(find.text('ChessMate'), findsOneWidget);
      expect(find.text('Offline'), findsOneWidget);
      expect(find.text('Online'), findsOneWidget);
    });

    testWidgets('opens on offline, so the app works with no account',
        (tester) async {
      await pumpHome(tester);
      // The opponent picker, which is the offline tab's whole point.
      expect(find.text('Play'), findsOneWidget);
      expect(find.textContaining('Level'), findsOneWidget);

      // Hot-seat sits below the fold, which is the right place for it: it is
      // the least-used of the three offline modes. The drag names its own
      // scrollable because the tab bar is one too.
      await tester.drag(find.byType(CustomScrollView), const Offset(0, -600));
      await tester.pump();
      expect(find.text('Two players'), findsOneWidget);
    });

    testWidgets('switching to online does not sign anybody in',
        (tester) async {
      // Swiping to a tab is not consent to be asked your age. The gate belongs
      // on the action, not on the navigation.
      await pumpHome(tester);
      await tester.tap(find.text('Online'));
      await settle(tester);

      expect(find.text('Quick pair'.toUpperCase()), findsOneWidget);
      expect(find.text('Not signed in'), findsOneWidget);
      // The age gate must be nowhere in sight.
      expect(find.textContaining('How old'), findsNothing);
    });

    testWidgets('the online tab offers rated pairing, rooms and arenas',
        (tester) async {
      await pumpHome(tester, tab: 1);
      expect(find.text('3+2'), findsOneWidget);
      expect(find.text('Create a room'), findsOneWidget);
      expect(find.text('Join with a code'), findsOneWidget);
      expect(find.text('ARENAS'), findsOneWidget);
    });

    testWidgets('a room code is described as unrated where it is offered',
        (tester) async {
      // Somebody handing a friend a code should not have to guess whether it
      // costs them rating points.
      await pumpHome(tester, tab: 1);
      expect(find.textContaining('Unrated'), findsOneWidget);
    });
  });
}
