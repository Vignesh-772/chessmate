import 'dart:convert';

import 'package:chessmate/core/auth/auth_client.dart';
import 'package:chessmate/core/auth/google_identity.dart';
import 'package:chessmate/features/account/age_gate_sheet.dart';
import 'package:chessmate/features/account/sign_in.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

const _session = '''
{"access_token":"a","refresh_token":"r","expires_in":900,
 "user":{"id":"11111111-1111-1111-1111-111111111111","display_name":"Ada",
         "age_bracket":"adult","is_guest":false,"may_use_voice":true}}
''';

const _needsBracket =
    '{"error":"age_bracket_required","message":"a new account must state its age bracket"}';

/// Everything the client actually put on the wire, which is what these tests
/// are really about.
List<Map<String, dynamic>> sent = [];

/// A stand-in for the plugin. The real one has no registered platform channel
/// under `flutter_test` and throws on the first call, so this is the only way
/// the flow above it can be exercised at all.
class FakeGoogle implements GoogleIdentitySource {
  FakeGoogle.token(String token) : _attempt = (idToken: token, trouble: null);
  FakeGoogle.trouble(GoogleTrouble trouble)
    : _attempt = (idToken: null, trouble: trouble);

  final GoogleAttempt _attempt;
  int signInCalls = 0;

  @override
  Future<GoogleAttempt> signIn() async {
    signInCalls++;
    return _attempt;
  }

  @override
  Future<void> signOut() async {}
}

AuthClient client(List<({int status, String body})> replies) {
  var call = 0;
  return AuthClient(
    baseUrl: 'https://example.invalid',
    httpClient: MockClient((request) async {
      sent.add(jsonDecode(request.body) as Map<String, dynamic>);
      final reply = replies[call.clamp(0, replies.length - 1)];
      call++;
      return http.Response(reply.body, reply.status);
    }),
  );
}

Future<SignInOutcome?> run(
  WidgetTester tester,
  AuthClient auth,
  GoogleIdentitySource google,
) async {
  SignInOutcome? outcome;
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async =>
                outcome = await ensureSignedIn(context, auth, google: google),
            child: const Text('go'),
          ),
        ),
      ),
    ),
  );
  await tester.tap(find.text('go'));
  await tester.pumpAndSettle();
  return outcome;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() {
    SharedPreferences.setMockInitialValues({});
    sent = [];
  });
  silentFailureTests();

  testWidgets('a returning Google account is never asked its age again', (
    tester,
  ) async {
    // The age answer governs whether voice is available. An account that has
    // already answered must not be able to answer differently on a new phone,
    // so the first exchange carries no bracket at all and the server — the only
    // thing that knows whether it has seen this identity — decides.
    final auth = client([(status: 200, body: _session)]);
    final google = FakeGoogle.token('google-id-token');

    await run(tester, auth, google);

    expect(
      find.byType(AgeGateSheet),
      findsOneWidget,
      reason:
          'the first sheet is still up; it is the age question that must '
          'not be re-asked, not the way in',
    );

    await tester.tap(find.text('Continue with Google'));
    await tester.pumpAndSettle();

    expect(sent.single['provider'], 'google');
    expect(sent.single['token'], 'google-id-token');
    expect(
      sent.single.containsKey('age_bracket'),
      isFalse,
      reason: 'a bracket here would let somebody re-answer the age question',
    );
  });

  testWidgets('a Google identity the server has never seen is asked its age', (
    tester,
  ) async {
    // The mirror of the rule above: the gate is not skipped for Google, it is
    // asked at the one moment the server says it genuinely has to be.
    final auth = client([
      (status: 400, body: _needsBracket),
      (status: 200, body: _session),
    ]);

    await run(tester, auth, FakeGoogle.token('google-id-token'));
    await tester.tap(find.text('Continue with Google'));
    await tester.pumpAndSettle();

    expect(
      find.text('How old are you?'),
      findsOneWidget,
      reason: 'the server said it needs a bracket before making the account',
    );
    expect(
      find.text('Continue with Google'),
      findsNothing,
      reason: 'asking again for the thing they have just done',
    );

    await tester.tap(find.text('13 to 17'));
    await tester.pumpAndSettle();

    expect(sent.length, 2);
    expect(sent.last['age_bracket'], 'under_18');
    expect(
      sent.last['token'],
      'google-id-token',
      reason: 'the same token is retried, not a second trip to Google',
    );
  });

  testWidgets('backing out of the age gate after Google creates no account', (
    tester,
  ) async {
    final auth = client([(status: 400, body: _needsBracket)]);

    await run(tester, auth, FakeGoogle.token('google-id-token'));
    await tester.tap(find.text('Continue with Google'));
    await tester.pumpAndSettle();

    // Dismiss the bracket question without answering it.
    Navigator.of(tester.element(find.text('How old are you?'))).pop();
    await tester.pumpAndSettle();

    expect(auth.isSignedIn, isFalse);
    expect(sent.length, 1, reason: 'no second exchange was attempted');
  });

  testWidgets('closing the Google chooser is not reported as a failure', (
    tester,
  ) async {
    // Changing your mind is a decision. Showing an error for it nags somebody
    // for doing something the interface offered them.
    final auth = client([(status: 200, body: _session)]);

    await run(tester, auth, FakeGoogle.trouble(GoogleTrouble.cancelled));
    await tester.tap(find.text('Continue with Google'));
    await tester.pumpAndSettle();

    expect(find.byType(GoogleProblem), findsNothing);
    expect(find.byType(ConnectionProblem), findsNothing);
    expect(sent, isEmpty, reason: 'nothing was ever sent to our server');
  });

  testWidgets(
    'a build with no OAuth client says so instead of blaming Google',
    (tester) async {
      // This one is our fault, and the message has to be honest about that —
      // otherwise the bug report says "Google sign-in is broken" and the actual
      // cause, a missing serverClientId, is invisible.
      final auth = client([(status: 200, body: _session)]);

      await run(tester, auth, FakeGoogle.trouble(GoogleTrouble.misconfigured));
      await tester.tap(find.text('Continue with Google'));
      await tester.pumpAndSettle();

      expect(find.byType(GoogleProblem), findsOneWidget);
      expect(
        find.textContaining('play as a guest'),
        findsOneWidget,
        reason:
            'an error that only reports failure leaves somebody at a dead '
            'end they could have walked around',
      );
    },
  );

  test('linking sends the id token with the caller\'s bearer token', () async {
    // Linking is how an account made on one phone becomes reachable from
    // another. It must go out authenticated as the account being added to, or
    // the server cannot know what to attach the identity to.
    String? authorization;
    final auth = AuthClient(
      baseUrl: 'https://example.invalid',
      httpClient: MockClient((request) async {
        authorization = request.headers['Authorization'];
        if (request.url.path.endsWith('/exchange')) {
          return http.Response(_session, 200);
        }
        return http.Response(
          jsonEncode({
            'id': '11111111-1111-1111-1111-111111111111',
            'display_name': 'Ada',
            'is_guest': false,
            'may_use_voice': true,
          }),
          200,
        );
      }),
    );

    await auth.signInAsGuest(AgeBracket.adult);
    expect(await auth.linkGoogle('google-id-token'), isTrue);
    expect(authorization, 'Bearer a');
    expect(
      auth.account!.isGuest,
      isFalse,
      reason: 'the reply is the updated account, and it replaces the old one',
    );
  });

  test('linking without a session does not reach the network', () async {
    var called = false;
    final auth = AuthClient(
      baseUrl: 'https://example.invalid',
      httpClient: MockClient((_) async {
        called = true;
        return http.Response('{}', 200);
      }),
    );

    expect(await auth.linkGoogle('google-id-token'), isFalse);
    expect(called, isFalse, reason: 'there is no account to link it to');
  });
}

/// The two ways this flow used to fail without saying anything.
void silentFailureTests() {
  const rejected = '{"error":"bad_identity_token",'
      '"message":"that token was minted for a different client"}';

  group('a token the server refuses', () {
    testWidgets('says why, instead of leaving the screen exactly as it was',
        (tester) async {
      // The bug reported over and over: pick a Google account, watch the sheet
      // close, and nothing happens. Google handed back a token, the server
      // said precisely what was wrong with it, and the app dropped the message
      // on the floor and returned a failure nobody renders. Picking an account
      // and having *nothing* happen is the least debuggable outcome this flow
      // has, and it was the one it produced.
      final auth = client([(status: 401, body: rejected)]);
      await run(tester, auth, FakeGoogle.token('a-real-looking-token'));
      await tester.tap(find.text('Continue with Google'));
      await tester.pumpAndSettle();

      expect(find.text('Couldn\'t sign you in'), findsOneWidget);
      expect(
        find.text('that token was minted for a different client'),
        findsOneWidget,
        reason: 'the server already knows what is wrong; show it',
      );
    });

    testWidgets('offers no retry, because retrying cannot help', (tester) async {
      final auth = client([(status: 401, body: rejected)]);
      await run(tester, auth, FakeGoogle.token('a-real-looking-token'));
      await tester.tap(find.text('Continue with Google'));
      await tester.pumpAndSettle();

      expect(find.text('Try again'), findsNothing);
      expect(find.text('Close'), findsOneWidget);
    });

    testWidgets('a network failure still offers the retry', (tester) async {
      // The one case where trying again is real advice.
      final auth = AuthClient(
        baseUrl: 'https://example.invalid',
        httpClient: MockClient((_) async => throw Exception('offline')),
      );
      await run(tester, auth, FakeGoogle.token('t'));
      await tester.tap(find.text('Continue with Google'));
      await tester.pumpAndSettle();

      expect(find.text('Can\'t reach ChessMate'), findsOneWidget);
      expect(find.text('Try again'), findsOneWidget);
    });
  });

  group('backing out of the chooser', () {
    testWidgets('is still silent, because it is a decision', (tester) async {
      final auth = client([(status: 200, body: _session)]);
      await run(tester, auth, FakeGoogle.trouble(GoogleTrouble.cancelled));
      await tester.tap(find.text('Continue with Google'));
      await tester.pumpAndSettle();

      expect(find.text('Couldn\'t sign you in'), findsNothing);
      expect(find.textContaining('Google sign-in isn\'t set up'), findsNothing);
    });
  });
}
